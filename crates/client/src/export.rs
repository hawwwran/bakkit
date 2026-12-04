// SPDX-License-Identifier: AGPL-3.0-or-later
//! Export of backed-up files as ZIP archives (ADR 0013, section 5): what
//! goes into one, under which name, and the archive itself, made a chunk
//! at a time so that whoever drives it can write, wait and stop in
//! between.
//!
//! Nothing here touches a file or decides where the bytes go. The
//! browser's worker drives it today; a desktop export would drive the same.
//!
//! An archive carries an index (`bakkit-export-index.json`) that names
//! every item with its IDs and what became of it. A file that could not be
//! read to its end stays in the archive as far as it was read, is named in
//! the index as incomplete, and has a note beside it: the archive is then
//! not complete and says so.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use bakkit_core::{
    ContentReader, FileKind, FileManifest, ManifestId, ObjectSource, ReferenceDigest, Repository,
    ZipWriter,
};
use bakkit_protocol::{Hex, VersionState};
use serde_json::{Value, json};

use crate::catalog::{Catalog, CatalogVersion, Change, is_lost_or_damaged};
use crate::http::FetchError;

pub const INDEX_NAME: &str = "bakkit-export-index.json";
/// Beside a file that was not read to its end.
const INCOMPLETE_SUFFIX: &str = ".bakkit-incomplete.txt";
/// Where the versions go that are not the file as it is now.
const HISTORY_DIRECTORY: &str = "_history";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Every file that exists now, as it is now.
    Current,
    /// Every version that can still be read: kept, waiting to be removed
    /// and held.
    History,
    /// These versions.
    Versions(Vec<Hex<16>>),
}

impl Selection {
    fn name(&self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::History => "history",
            Self::Versions(_) => "versions",
        }
    }
}

/// One version that an export is to hold.
#[derive(Debug, Clone)]
pub struct ExportItem {
    /// Its name in the archive: relative, safe for [`ZipWriter`], and no
    /// other item's.
    pub archive_path: String,
    pub version: CatalogVersion,
    pub manifest_id: ManifestId,
    pub manifest: FileManifest,
    pub reference_digest: ReferenceDigest,
}

impl ExportItem {
    /// A symbolic link is named in the index with where it points, and is
    /// not made: an archive is opened on systems and by tools that would
    /// each do something else with one.
    pub fn link_target(&self) -> Option<String> {
        match &self.manifest.kind {
            FileKind::File => None,
            FileKind::Symlink { target } => Some(String::from_utf8_lossy(target).into_owned()),
        }
    }

    pub fn bytes(&self) -> u64 {
        if self.link_target().is_some() {
            0
        } else {
            self.manifest.size
        }
    }
}

/// What a selection comes to. The order is the archive's.
#[derive(Debug, Clone, Default)]
pub struct ExportPlan {
    pub items: Vec<ExportItem>,
    /// Versions that were asked for and cannot be exported, with the
    /// reason: their manifest cannot be read, the server is removing them,
    /// or they are not there.
    pub left_out: Vec<LeftOut>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub version_id: String,
    pub root_id: Option<String>,
    pub file_id: Option<String>,
    pub commit_seq: Option<u64>,
    pub reason: &'static str,
}

impl LeftOut {
    fn json(&self) -> Value {
        json!({
            "version_id": self.version_id,
            "root_id": self.root_id,
            "file_id": self.file_id,
            "commit_seq": self.commit_seq,
            "reason": self.reason,
        })
    }
}

/// The folder of a root in an archive. A root has no name on the server:
/// which folder of which computer it was is known to that computer only.
pub fn root_folder(root_id: &str) -> String {
    format!("folder-{}", root_id.chars().take(8).collect::<String>())
}

pub fn state_label(state: VersionState) -> &'static str {
    match state {
        VersionState::Retained => "kept",
        VersionState::Pending => "pending",
        VersionState::Held => "held",
        VersionState::Purging => "being-removed",
    }
}

/// A path as a ZIP tool on any system takes it: what a backup may hold and
/// a ZIP name may not (a backslash, a control character) becomes `_`.
fn safe(path: &str) -> String {
    path.chars()
        .map(|c| if c == '\\' || c.is_control() { '_' } else { c })
        .collect()
}

/// The names in an archive as the systems it is unpacked on see them: two
/// names that differ only in case are one file on Windows and on macOS,
/// and a file cannot have the name of a folder that another entry needs.
#[derive(Debug, Default)]
struct ArchiveNames {
    files: BTreeSet<String>,
    folders: BTreeSet<String>,
}

impl ArchiveNames {
    fn is_free(&self, name: &str) -> bool {
        let folded = name.to_lowercase();
        !self.files.contains(&folded)
            && !self.folders.contains(&folded)
            && !self.is_inside_a_file(name)
    }

    /// Whether one of the folders of `name` is a file's name: no mark on
    /// the name itself frees it then.
    fn is_inside_a_file(&self, name: &str) -> bool {
        let folded = name.to_lowercase();
        folders_of(&folded).any(|folder| self.files.contains(folder))
    }

    /// Takes `name` if it is free, and says whether it did.
    fn take(&mut self, name: &str) -> bool {
        if !self.is_free(name) {
            return false;
        }
        let folded = name.to_lowercase();
        self.folders.extend(folders_of(&folded).map(str::to_owned));
        self.files.insert(folded);
        true
    }
}

/// `a/b/c.txt` gives `a` and `a/b`.
fn folders_of(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(at, _)| &path[..at])
}

/// `name` with `mark` before its extension: `report (v41 pending).odt`.
fn marked(path: &str, mark: &str) -> String {
    let (directory, name) = match path.rfind('/') {
        Some(at) => (&path[..=at], &path[at + 1..]),
        None => ("", path),
    };
    // A leading dot is a hidden file's, not an extension's.
    match name.rfind('.').filter(|at| *at > 0) {
        Some(at) => format!("{directory}{}{mark}{}", &name[..at], &name[at..]),
        None => format!("{directory}{name}{mark}"),
    }
}

impl ExportPlan {
    pub fn of(catalog: &Catalog, selection: &Selection) -> Self {
        let mut plan = Self::default();
        let current: BTreeSet<[u8; 16]> = catalog
            .files_at(None)
            .iter()
            .map(|file| file.version.version_id.0)
            .collect();
        let wanted: Vec<&CatalogVersion> = match selection {
            Selection::Current => catalog
                .versions()
                .iter()
                .filter(|version| current.contains(&version.version_id.0))
                .collect(),
            Selection::History => catalog.versions().iter().collect(),
            Selection::Versions(ids) => {
                let by_id: BTreeMap<[u8; 16], &CatalogVersion> = catalog
                    .versions()
                    .iter()
                    .map(|version| (version.version_id.0, version))
                    .collect();
                let mut found = Vec::new();
                for id in ids {
                    match by_id.get(&id.0) {
                        Some(version) => found.push(*version),
                        None => plan.left_out.push(LeftOut {
                            version_id: id.to_string(),
                            root_id: None,
                            file_id: None,
                            commit_seq: None,
                            reason: "the server has no such version any more",
                        }),
                    }
                }
                found
            }
        };
        if *selection == Selection::Current {
            for lost in catalog.unreadable_at(None) {
                plan.leave_out(lost, "the record of this version cannot be read");
            }
        }
        let mut taken = ArchiveNames::default();
        taken.take(INDEX_NAME);
        // The files as they are now first, so that they get their plain
        // names; then the history, oldest first.
        let (now, before): (Vec<_>, Vec<_>) = wanted
            .into_iter()
            .partition(|version| current.contains(&version.version_id.0));
        for version in now.into_iter().chain(before) {
            let (manifest_id, manifest, reference_digest) = match &version.change {
                Change::Content {
                    manifest_id,
                    manifest,
                    reference_digest,
                } => (*manifest_id, manifest.as_ref().clone(), *reference_digest),
                // A deletion holds nothing to export.
                Change::Deleted => continue,
                Change::Unreadable => {
                    plan.leave_out(version, "the record of this version cannot be read");
                    continue;
                }
            };
            if version.state == VersionState::Purging {
                plan.leave_out(version, "the server is removing this version");
                continue;
            }
            let folder = root_folder(&version.root_id.to_string());
            let path = safe(&manifest.relative_path);
            let plain = format!("{folder}/{path}");
            let versioned = || {
                let mark = format!(" (v{} {})", version.commit_seq, state_label(version.state));
                marked(&format!("{HISTORY_DIRECTORY}/{folder}/{path}"), &mark)
            };
            let is_current = current.contains(&version.version_id.0);
            let mut archive_path = if is_current || *selection != Selection::History {
                plain
            } else {
                versioned()
            };
            if !taken.is_free(&archive_path) {
                archive_path = versioned();
            }
            let mut again = 1;
            while !taken.is_free(&archive_path) && !taken.is_inside_a_file(&archive_path) {
                again += 1;
                archive_path = marked(&versioned(), &format!(" ({again})"));
            }
            if taken.is_inside_a_file(&archive_path) {
                plan.leave_out(
                    version,
                    "one of its folders has the name of another file in the archive",
                );
                continue;
            }
            // A manifest's path is checked when it is read, so this holds;
            // an archive is not the place to find out that it does not.
            if ZipWriter::check_name(&archive_path).is_err() {
                plan.leave_out(version, "its path cannot be a name in an archive");
                continue;
            }
            taken.take(&archive_path);
            plan.items.push(ExportItem {
                archive_path,
                version: version.clone(),
                manifest_id,
                manifest,
                reference_digest,
            });
        }
        plan
    }

    /// What the whole export holds and which archive holds what, for a
    /// user who saves the archives one by one and wants to tick them off.
    /// Each archive's own index says how its files came out.
    pub fn index(&self, header: &IndexHeader, limit: u64) -> Value {
        let batches = self.batches(limit);
        let archives: Vec<Value> = batches
            .iter()
            .enumerate()
            .map(|(at, range)| {
                let items = &self.items[range.clone()];
                json!({
                    "number": at + 1,
                    "files": items.len(),
                    "bytes": items.iter().map(ExportItem::bytes).sum::<u64>(),
                })
            })
            .collect();
        let entries: Vec<Value> = batches
            .iter()
            .enumerate()
            .flat_map(|(at, range)| {
                self.items[range.clone()].iter().map(move |item| {
                    json!({
                        "archive": at + 1,
                        "path": item.archive_path,
                        "version_id": item.version.version_id.to_string(),
                        "commit_seq": item.version.commit_seq,
                        "state": state_label(item.version.state),
                        "size": item.manifest.size,
                        "sha256": hex(&item.manifest.content_sha256),
                        "link_target": item.link_target(),
                    })
                })
            })
            .collect();
        json!({
            "format": "bakkit-export-plan",
            "format_version": 1,
            "account_id": header.account_id,
            "repository_id": header.repository_id,
            "selection": header.selection,
            "created_at": header.created_at,
            "archives": archives,
            "entries": entries,
            "left_out": self.left_out.iter().map(LeftOut::json).collect::<Vec<_>>(),
        })
    }

    fn leave_out(&mut self, version: &CatalogVersion, reason: &'static str) {
        self.left_out.push(LeftOut {
            version_id: version.version_id.to_string(),
            root_id: Some(version.root_id.to_string()),
            file_id: Some(version.file_id.to_string()),
            commit_seq: Some(version.commit_seq),
            reason,
        });
    }

    pub fn bytes(&self) -> u64 {
        self.items.iter().map(ExportItem::bytes).sum()
    }

    /// The plan cut into archives of at most `limit` bytes of content
    /// each, in order. A file larger than the limit is an archive by
    /// itself. No batch is empty unless the plan is.
    pub fn batches(&self, limit: u64) -> Vec<Range<usize>> {
        let mut batches = Vec::new();
        let (mut begin, mut held) = (0, 0_u64);
        for (index, item) in self.items.iter().enumerate() {
            if index > begin && held.saturating_add(item.bytes()) > limit {
                batches.push(begin..index);
                (begin, held) = (index, 0);
            }
            held = held.saturating_add(item.bytes());
        }
        if begin < self.items.len() || batches.is_empty() {
            batches.push(begin..self.items.len());
        }
        batches
    }
}

/// What the index says about the export as a whole.
#[derive(Debug, Clone)]
pub struct IndexHeader {
    pub account_id: String,
    pub repository_id: String,
    pub selection: &'static str,
    /// Unix seconds of the exporting machine's clock.
    pub created_at: i64,
    /// This archive's number among the archives of the export, from 1.
    pub batch: usize,
    pub batches: usize,
}

impl IndexHeader {
    pub fn new(
        account_id: String,
        repository_id: String,
        selection: &Selection,
        created_at: i64,
        batch: usize,
        batches: usize,
    ) -> Self {
        Self {
            account_id,
            repository_id,
            selection: selection.name(),
            created_at,
            batch,
            batches,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Exported,
    Link(String),
    Incomplete {
        bytes: u64,
        reason: String,
    },
    NotExported(String),
    /// Whole, but what the server lists for it is not what the device
    /// that backed it up signed.
    RecordMismatch,
}

/// What an export did, for whoever shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportReport {
    pub files: u64,
    pub bytes: u64,
    /// Archive path and reason of every item that is not whole in the
    /// archive.
    pub failures: Vec<(String, String)>,
    pub mismatched: Vec<String>,
    /// The export ended before its last item: the reason.
    pub stopped: Option<String>,
    /// No read lease covered the whole export.
    pub unprotected: bool,
    /// Versions that were asked for and cannot be exported at all.
    pub left_out: usize,
}

impl ExportReport {
    /// Whether what was asked for is all there, verified.
    pub fn complete(&self) -> bool {
        self.failures.is_empty()
            && self.mismatched.is_empty()
            && self.stopped.is_none()
            && self.left_out == 0
    }
}

pub enum Step {
    /// The next bytes of the archive. There are more.
    More(Vec<u8>),
    /// The archive's last bytes.
    Done(Vec<u8>),
}

/// Makes one archive, a step at a time.
pub struct Exporter {
    header: IndexHeader,
    items: Vec<ExportItem>,
    left_out: Vec<LeftOut>,
    outcomes: Vec<Outcome>,
    zip: ZipWriter,
    reading: Option<ContentReader>,
    report: ExportReport,
    /// Names the archive's entries have or will have: a note takes one
    /// that is not among them.
    names: ArchiveNames,
    /// The archive's length once it is ended.
    length: Option<u64>,
}

impl Exporter {
    pub fn new(header: IndexHeader, items: Vec<ExportItem>, left_out: Vec<LeftOut>) -> Self {
        let mut names = ArchiveNames::default();
        names.take(INDEX_NAME);
        for item in &items {
            names.take(&item.archive_path);
        }
        Self {
            names,
            header,
            items,
            outcomes: Vec::new(),
            zip: ZipWriter::new(),
            reading: None,
            report: ExportReport {
                left_out: left_out.len(),
                ..ExportReport::default()
            },
            left_out,
            length: None,
        }
    }

    pub fn report(&self) -> &ExportReport {
        &self.report
    }

    /// Items dealt with so far, and all of them.
    pub fn progress(&self) -> (usize, usize) {
        (self.outcomes.len(), self.items.len())
    }

    /// Bytes of the archive made so far.
    pub fn written(&self) -> u64 {
        self.length.unwrap_or_else(|| self.zip.offset())
    }

    pub fn is_done(&self) -> bool {
        self.length.is_some()
    }

    /// The read lease was lost or never given: a removal that came due
    /// during the export was not held back.
    pub fn note_unprotected(&mut self) {
        self.report.unprotected = true;
    }

    /// The next piece of the archive: at most one chunk of one file, with
    /// what frames it.
    pub fn step<S: ObjectSource<Error = FetchError>>(
        &mut self,
        repository: &Repository,
        source: &mut S,
    ) -> Step {
        let mut out = Vec::new();
        loop {
            if self.is_done() {
                return Step::Done(out);
            }
            let Some(item) = self.items.get(self.outcomes.len()) else {
                return Step::Done(self.end(out));
            };
            if self.reading.is_none() {
                if let Some(target) = item.link_target() {
                    self.outcomes.push(Outcome::Link(target));
                    continue;
                }
                out.extend(self.zip.begin_file(
                    &item.archive_path,
                    item.manifest.mtime_ns.div_euclid(1_000_000_000),
                    item.manifest.mode,
                ));
                self.reading = Some(ContentReader::new(&item.manifest));
            }
            let reader = self.reading.as_mut().expect("opened above");
            match reader.next_chunk(repository, source) {
                Ok(Some(chunk)) => {
                    self.zip.data(&chunk);
                    self.report.bytes += chunk.len() as u64;
                    out.extend(chunk);
                    return Step::More(out);
                }
                Ok(None) => {
                    out.extend(self.zip.end_file());
                    let references = self
                        .reading
                        .take()
                        .and_then(ContentReader::into_references)
                        .expect("the reader said that the content is whole");
                    self.report.files += 1;
                    if references.digest(item.manifest_id) == item.reference_digest {
                        self.outcomes.push(Outcome::Exported);
                    } else {
                        self.report.mismatched.push(item.archive_path.clone());
                        self.outcomes.push(Outcome::RecordMismatch);
                    }
                    return Step::More(out);
                }
                Err(error) => {
                    let bytes = reader.bytes();
                    let reason = error.to_string();
                    let path = item.archive_path.clone();
                    self.reading = None;
                    out.extend(self.zip.end_file());
                    out.extend(self.note(&path, bytes, &reason));
                    self.report.failures.push((path, reason.clone()));
                    self.outcomes.push(Outcome::Incomplete {
                        bytes,
                        reason: reason.clone(),
                    });
                    // An object that is gone or damaged is this file's
                    // loss. A server that cannot be asked is everybody's:
                    // going on would mark every file after this as lost.
                    if !is_lost_or_damaged(&error) {
                        return Step::Done(self.stop(out, reason));
                    }
                    return Step::More(out);
                }
            }
        }
    }

    /// Ends the archive where it is: asked for by the user, or because
    /// the output could not be written. What was made so far is a valid
    /// archive that says what it lacks.
    pub fn stop_now(&mut self, reason: &str) -> Vec<u8> {
        if self.is_done() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(reader) = self.reading.take() {
            let item = &self.items[self.outcomes.len()];
            let (path, bytes) = (item.archive_path.clone(), reader.bytes());
            out.extend(self.zip.end_file());
            out.extend(self.note(&path, bytes, reason));
            self.report.failures.push((path, reason.to_owned()));
            self.outcomes.push(Outcome::Incomplete {
                bytes,
                reason: reason.to_owned(),
            });
        }
        self.stop(out, reason.to_owned())
    }

    fn stop(&mut self, out: Vec<u8>, reason: String) -> Vec<u8> {
        while self.outcomes.len() < self.items.len() {
            self.outcomes.push(Outcome::NotExported(reason.clone()));
        }
        self.report.stopped = Some(reason);
        self.end(out)
    }

    /// A small text beside a file that is not whole, for somebody who
    /// opens the archive and never looks at the index.
    fn note(&mut self, path: &str, bytes: u64, reason: &str) -> Vec<u8> {
        let text = format!(
            "Bakkit could not read this file to its end.\n\n\
             The file beside this note holds the first {bytes} bytes and is NOT the whole file.\n\
             Reason: {reason}\n"
        );
        // A backup may hold a file of the note's own name: the unpacked
        // note of an earlier export, backed up since.
        let mut name = format!("{path}{INCOMPLETE_SUFFIX}");
        let mut number = 2;
        while !self.names.take(&name) {
            name = format!("{path}.{number}{INCOMPLETE_SUFFIX}");
            number += 1;
        }
        let mut out = self.zip.begin_file(&name, self.header.created_at, 0o644);
        self.zip.data(text.as_bytes());
        out.extend_from_slice(text.as_bytes());
        out.extend(self.zip.end_file());
        out
    }

    fn end(&mut self, mut out: Vec<u8>) -> Vec<u8> {
        let index =
            serde_json::to_vec_pretty(&self.index_when(true)).expect("the index is plain JSON");
        out.extend(
            self.zip
                .begin_file(INDEX_NAME, self.header.created_at, 0o644),
        );
        self.zip.data(&index);
        out.extend(index);
        out.extend(self.zip.end_file());
        let zip = std::mem::take(&mut self.zip);
        let before_the_end = zip.offset();
        let end = zip.finish();
        self.length = Some(before_the_end + end.len() as u64);
        out.extend(end);
        out
    }

    /// The index as it stands: after the last step, the archive's.
    pub fn index(&self) -> Value {
        self.index_when(self.is_done())
    }

    fn index_when(&self, ended: bool) -> Value {
        let entries: Vec<Value> = self
            .items
            .iter()
            .enumerate()
            .map(|(at, item)| {
                let (result, detail) = match self.outcomes.get(at) {
                    Some(Outcome::Exported) => ("exported", Value::Null),
                    Some(Outcome::Link(target)) => ("link-not-made", json!({ "target": target })),
                    Some(Outcome::Incomplete { bytes, reason }) => (
                        "incomplete",
                        json!({ "bytes_in_archive": bytes, "reason": reason }),
                    ),
                    Some(Outcome::NotExported(reason)) => {
                        ("not-exported", json!({ "reason": reason }))
                    }
                    Some(Outcome::RecordMismatch) => (
                        "exported-record-mismatch",
                        json!({ "reason": "the server's record of this version's objects is not what the backing-up device signed" }),
                    ),
                    None => ("not-exported", json!({ "reason": "the export has not come to it" })),
                };
                json!({
                    "path": item.archive_path,
                    "result": result,
                    "detail": detail,
                    "root_id": item.version.root_id.to_string(),
                    "file_id": item.version.file_id.to_string(),
                    "version_id": item.version.version_id.to_string(),
                    "commit_seq": item.version.commit_seq,
                    "received_at": item.version.received_at,
                    "state": state_label(item.version.state),
                    "removal_not_before": item.version.eligible_at,
                    "original_path": item.manifest.relative_path,
                    "size": item.manifest.size,
                    "sha256": hex(&item.manifest.content_sha256),
                    "modified_ns": item.manifest.mtime_ns,
                    "mode": format!("{:o}", item.manifest.mode & 0o7777),
                })
            })
            .collect();
        let left_out: Vec<Value> = self.left_out.iter().map(LeftOut::json).collect();
        json!({
            "format": "bakkit-export-index",
            "format_version": 1,
            "account_id": self.header.account_id,
            "repository_id": self.header.repository_id,
            "selection": self.header.selection,
            "created_at": self.header.created_at,
            "archive": { "number": self.header.batch, "of": self.header.batches },
            "complete": ended && self.report.complete(),
            "stopped": self.report.stopped,
            "read_lease_for_the_whole_export": !self.report.unprotected,
            "entries": entries,
            "left_out": left_out,
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::Command;

    use bakkit_core::{
        AccountId, FileEntry, FileId, ObjectId, ObjectSink, OsRandom, RepositoryId,
        RepositorySecrets, RootId, SealedObject, back_up_file,
    };

    use super::*;

    /// Objects in memory. `lose` makes one of them gone, `down` makes the
    /// server answer nothing useful from then on.
    #[derive(Default)]
    struct Store {
        objects: Vec<(ObjectId, Vec<u8>)>,
        last_digest: ReferenceDigest,
        down: bool,
    }

    impl ObjectSink for Store {
        type Error = std::convert::Infallible;

        fn put(&mut self, object: SealedObject) -> Result<(), Self::Error> {
            self.last_digest = object.reference_digest;
            self.objects.push((object.id, object.blob));
            Ok(())
        }
    }

    impl ObjectSource for Store {
        type Error = FetchError;

        fn get(&mut self, id: ObjectId) -> Result<Vec<u8>, FetchError> {
            if self.down {
                return Err(FetchError::Status(503));
            }
            self.objects
                .iter()
                .find(|(stored, _)| *stored == id)
                .map(|(_, blob)| blob.clone())
                .ok_or(FetchError::Refused {
                    status: 404,
                    code: "OBJECT_NOT_FOUND".to_owned(),
                })
        }
    }

    struct Fixture {
        repository: Repository,
        store: Store,
        versions: Vec<CatalogVersion>,
    }

    impl Fixture {
        fn new() -> Self {
            let secrets = RepositorySecrets::generate(&mut OsRandom);
            Self {
                repository: Repository::new(
                    AccountId::from_bytes([7; 16]),
                    RepositoryId::from_bytes([8; 16]),
                    &secrets,
                ),
                store: Store::default(),
                versions: Vec::new(),
            }
        }

        fn add(&mut self, file: u8, path: &str, content: &[u8], state: VersionState) -> u64 {
            let commit_seq = self.versions.len() as u64 + 1;
            let (root_id, file_id) = (
                RootId::from_bytes([0xab; 16]),
                FileId::from_bytes([file; 16]),
            );
            let entry = FileEntry {
                root_id,
                file_id,
                relative_path: path.to_owned(),
                mode: 0o640,
                mtime_ns: 1_796_346_123_000_000_000,
            };
            let (manifest_id, manifest) = back_up_file(
                &self.repository,
                entry,
                content,
                &mut OsRandom,
                &mut self.store,
            )
            .unwrap();
            self.versions.push(CatalogVersion {
                commit_seq,
                version_id: Hex([commit_seq as u8; 16]),
                received_at: "2026-12-03 10:00:00.000000".to_owned(),
                root_id,
                file_id,
                change: Change::Content {
                    manifest_id,
                    manifest: Box::new(manifest),
                    reference_digest: self.store.last_digest,
                },
                state,
                reason: None,
                eligible_at: (state == VersionState::Pending).then_some(1_800_000_000),
            });
            commit_seq
        }

        fn delete(&mut self, file: u8) {
            let commit_seq = self.versions.len() as u64 + 1;
            self.versions.push(CatalogVersion {
                commit_seq,
                version_id: Hex([commit_seq as u8; 16]),
                received_at: "2026-12-03 11:00:00.000000".to_owned(),
                root_id: RootId::from_bytes([0xab; 16]),
                file_id: FileId::from_bytes([file; 16]),
                change: Change::Deleted,
                state: VersionState::Retained,
                reason: None,
                eligible_at: None,
            });
        }

        fn plan(&self, selection: &Selection) -> ExportPlan {
            ExportPlan::of(&Catalog::of_versions(self.versions.clone()), selection)
        }

        /// Runs an export to its end, or stops it by hand after `stop_after` steps.
        fn export(
            &mut self,
            selection: &Selection,
            stop_after: Option<usize>,
        ) -> (Vec<u8>, ExportReport, Value) {
            let plan = self.plan(selection);
            let header = IndexHeader::new(
                "07".repeat(16),
                "08".repeat(16),
                selection,
                1_796_400_000,
                1,
                1,
            );
            let mut exporter = Exporter::new(header, plan.items, plan.left_out);
            let mut archive = Vec::new();
            let mut steps = 0;
            loop {
                if stop_after == Some(steps) {
                    archive.extend(exporter.stop_now("the export was cancelled"));
                    break;
                }
                steps += 1;
                match exporter.step(&self.repository, &mut self.store) {
                    Step::More(bytes) => archive.extend(bytes),
                    Step::Done(bytes) => {
                        archive.extend(bytes);
                        break;
                    }
                }
            }
            assert!(exporter.is_done());
            assert_eq!(exporter.written(), archive.len() as u64);
            (archive, exporter.report().clone(), exporter.index())
        }
    }

    /// What two tools that are not ours make of the archive: `unzip -t`
    /// has to find nothing wrong, and Python's `zipfile` gives the names
    /// with the SHA-256 of what it reads.
    fn read_back(name: &str, archive: &[u8]) -> BTreeMap<String, String> {
        let path =
            std::env::temp_dir().join(format!("bakkit-export-{}-{name}.zip", std::process::id()));
        std::fs::File::create(&path)
            .unwrap()
            .write_all(archive)
            .unwrap();
        let tested = Command::new("unzip")
            .arg("-tqq")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            tested.status.success(),
            "unzip: {}{}",
            String::from_utf8_lossy(&tested.stdout),
            String::from_utf8_lossy(&tested.stderr)
        );
        let script = "import hashlib, json, sys, zipfile\n\
                      z = zipfile.ZipFile(sys.argv[1])\n\
                      assert z.testzip() is None\n\
                      print(json.dumps({i.filename: hashlib.sha256(z.read(i)).hexdigest() for i in z.infolist()}))";
        let listed = Command::new("python3")
            .args(["-I", "-c", script])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            listed.status.success(),
            "{}",
            String::from_utf8_lossy(&listed.stderr)
        );
        std::fs::remove_file(&path).unwrap();
        serde_json::from_slice(&listed.stdout).unwrap()
    }

    fn sha256(bytes: &[u8]) -> String {
        hex(&bakkit_core::content_sha256(bytes).unwrap())
    }

    fn entry<'a>(index: &'a Value, path: &str) -> &'a Value {
        index["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == path)
            .unwrap_or_else(|| panic!("{path} is not in the index: {index}"))
    }

    #[test]
    fn the_files_as_they_are_now_come_out_whole_and_other_tools_read_them() {
        let mut fixture = Fixture::new();
        let large: Vec<u8> = (0..3_500_000_u32)
            .map(|n| (n % 251) as u8 ^ (n >> 11) as u8)
            .collect();
        fixture.add(1, "notes.txt", b"an older text", VersionState::Retained);
        fixture.add(
            1,
            "notes.txt",
            b"the text as it is now",
            VersionState::Retained,
        );
        fixture.add(
            2,
            "pictures/léto 2026/pláž.raw",
            &large,
            VersionState::Retained,
        );
        fixture.add(3, "empty", b"", VersionState::Retained);
        fixture.add(4, "gone.txt", b"deleted since", VersionState::Retained);
        fixture.delete(4);

        let (archive, report, index) = fixture.export(&Selection::Current, None);
        assert!(report.complete(), "{report:?}");
        assert_eq!((report.files, report.bytes), (3, 21 + 3_500_000));
        let read = read_back("current", &archive);
        assert_eq!(
            read["folder-abababab/notes.txt"],
            sha256(b"the text as it is now")
        );
        assert_eq!(
            read["folder-abababab/pictures/léto 2026/pláž.raw"],
            sha256(&large)
        );
        assert_eq!(read["folder-abababab/empty"], sha256(b""));
        assert_eq!(read.len(), 4, "three files and the index: {read:?}");

        assert_eq!(index["complete"], true);
        assert_eq!(index["selection"], "current");
        let notes = entry(&index, "folder-abababab/notes.txt");
        assert_eq!(notes["result"], "exported");
        assert_eq!(notes["commit_seq"], 2);
        assert_eq!(notes["sha256"], sha256(b"the text as it is now"));
        // The index in the archive is the one the exporter reports.
        let inside = read[INDEX_NAME].clone();
        assert_eq!(inside, sha256(&serde_json::to_vec_pretty(&index).unwrap()));
    }

    /// W08: no version is left out because another has its name.
    #[test]
    fn the_whole_history_has_every_version_under_a_name_of_its_own() {
        let mut fixture = Fixture::new();
        fixture.add(1, "report.odt", b"first", VersionState::Pending);
        fixture.add(1, "report.odt", b"second", VersionState::Held);
        fixture.add(1, "report.odt", b"third", VersionState::Retained);
        // Another file that came to have the same path, and one without
        // an extension, hidden, and deleted since.
        fixture.add(2, "report.odt", b"of another file", VersionState::Retained);
        fixture.add(3, ".profile", b"hidden", VersionState::Retained);
        fixture.delete(3);
        fixture.add(5, "going", b"being removed", VersionState::Purging);

        let (archive, report, index) = fixture.export(&Selection::History, None);
        // Everything that can be exported is there, whole; the version the
        // server is removing is why this is not all that was asked for.
        assert_eq!((report.failures.len(), report.left_out), (0, 1));
        assert!(!report.complete(), "{report:?}");
        let read = read_back("history", &archive);
        let expected = [
            ("folder-abababab/report.odt", &b"of another file"[..]),
            ("_history/folder-abababab/report (v1 pending).odt", b"first"),
            ("_history/folder-abababab/report (v2 held).odt", b"second"),
            ("_history/folder-abababab/report (v3 kept).odt", b"third"),
            ("_history/folder-abababab/.profile (v5 kept)", b"hidden"),
        ];
        for (path, content) in expected {
            assert_eq!(read.get(path), Some(&sha256(content)), "{path} in {read:?}");
        }
        assert_eq!(read.len(), expected.len() + 1);
        assert_eq!(entry(&index, expected[1].0)["state"], "pending");
        assert_eq!(
            entry(&index, expected[1].0)["removal_not_before"],
            1_800_000_000
        );
        // What the server is removing is named, not passed over, and the
        // archive does not call itself complete.
        assert_eq!(index["left_out"][0]["commit_seq"], 7);
        assert_eq!(index["complete"], false);
    }

    /// W12: a lost object is that file's loss, said by name; the rest is
    /// exported and the whole is not called complete.
    #[test]
    fn a_file_that_cannot_be_read_to_its_end_is_named_and_the_others_are_exported() {
        let mut fixture = Fixture::new();
        fixture.add(1, "a.txt", b"whole", VersionState::Retained);
        let large: Vec<u8> = (0..3_000_000_u32).map(|n| (n * 7 % 253) as u8).collect();
        fixture.add(2, "b.bin", &large, VersionState::Retained);
        fixture.add(3, "c.txt", b"whole too", VersionState::Retained);
        // The last chunk of b.bin: stored right before its manifest, which
        // the two objects of c.txt follow.
        let lost = fixture.store.objects.len() - 4;
        fixture.store.objects.remove(lost);

        let (archive, report, index) = fixture.export(&Selection::Current, None);
        assert!(!report.complete());
        assert_eq!(report.files, 2);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].0, "folder-abababab/b.bin");
        assert_eq!(report.stopped, None);
        let read = read_back("lost", &archive);
        assert_eq!(read["folder-abababab/a.txt"], sha256(b"whole"));
        assert_eq!(read["folder-abababab/c.txt"], sha256(b"whole too"));
        assert!(read.contains_key("folder-abababab/b.bin.bakkit-incomplete.txt"));
        assert_ne!(read["folder-abababab/b.bin"], sha256(&large));
        let broken = entry(&index, "folder-abababab/b.bin");
        assert_eq!(broken["result"], "incomplete");
        assert!(broken["detail"]["bytes_in_archive"].as_u64().unwrap() < 3_000_000);
        assert_eq!(index["complete"], false);
    }

    /// The note beside a file that is not whole never takes the name of a
    /// file of the backup.
    #[test]
    fn the_note_of_an_incomplete_file_does_not_take_another_files_name() {
        let mut fixture = Fixture::new();
        fixture.add(
            1,
            "b.bin.bakkit-incomplete.txt",
            b"a note from last time",
            VersionState::Retained,
        );
        let large: Vec<u8> = (0..3_000_000_u32).map(|n| (n * 7 % 253) as u8).collect();
        fixture.add(2, "b.bin", &large, VersionState::Retained);
        fixture.add(3, "c.txt", b"whole too", VersionState::Retained);
        let lost = fixture.store.objects.len() - 4;
        fixture.store.objects.remove(lost);

        let (archive, report, _) = fixture.export(&Selection::Current, None);
        assert_eq!(report.failures.len(), 1);
        let read = read_back("note-name", &archive);
        assert_eq!(
            read["folder-abababab/b.bin.bakkit-incomplete.txt"],
            sha256(b"a note from last time")
        );
        assert!(read.contains_key("folder-abababab/b.bin.2.bakkit-incomplete.txt"));
        // The three files, the note and the index, each under its own name.
        assert_eq!(read.len(), 5);
    }

    /// Names that would be one file once unpacked, because they differ
    /// only in case or because one is a folder of the other, are kept
    /// apart in the archive.
    #[test]
    fn names_that_would_be_one_file_once_unpacked_are_kept_apart() {
        let mut fixture = Fixture::new();
        let once_a_file = fixture.add(1, "docs", b"once a file", VersionState::Retained);
        fixture.delete(1);
        let now_a_folder = fixture.add(
            2,
            "docs/readme.txt",
            b"now a folder",
            VersionState::Retained,
        );
        let upper = fixture.add(3, "Photo.JPG", b"one", VersionState::Retained);
        let lower = fixture.add(4, "photo.jpg", b"another", VersionState::Retained);
        let chosen = [once_a_file, now_a_folder, upper, lower]
            .map(|seq| Hex([seq as u8; 16]))
            .to_vec();

        let plan = fixture.plan(&Selection::Versions(chosen));
        let names: Vec<&str> = plan
            .items
            .iter()
            .map(|item| item.archive_path.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "folder-abababab/docs/readme.txt",
                "folder-abababab/Photo.JPG",
                "_history/folder-abababab/photo (v5 kept).jpg",
                "_history/folder-abababab/docs (v1 kept)",
            ]
        );
        assert!(plan.left_out.is_empty());
    }

    #[test]
    fn a_server_that_stops_answering_ends_the_export_and_the_archive_says_so() {
        let mut fixture = Fixture::new();
        fixture.add(1, "a.txt", b"whole", VersionState::Retained);
        fixture.add(2, "b.txt", b"never read", VersionState::Retained);
        fixture.add(3, "c.txt", b"never read either", VersionState::Retained);
        let plan = fixture.plan(&Selection::Current);
        let header = IndexHeader::new(String::new(), String::new(), &Selection::Current, 0, 1, 1);
        let mut exporter = Exporter::new(header, plan.items, plan.left_out);
        let mut archive = Vec::new();
        loop {
            let (files, _) = exporter.progress();
            fixture.store.down = files == 1;
            match exporter.step(&fixture.repository, &mut fixture.store) {
                Step::More(bytes) => archive.extend(bytes),
                Step::Done(bytes) => {
                    archive.extend(bytes);
                    break;
                }
            }
        }
        let report = exporter.report();
        assert!(report.stopped.is_some());
        assert!(!report.complete());
        let index = exporter.index();
        assert_eq!(entry(&index, "folder-abababab/a.txt")["result"], "exported");
        assert_eq!(
            entry(&index, "folder-abababab/b.txt")["result"],
            "incomplete"
        );
        assert_eq!(
            entry(&index, "folder-abababab/c.txt")["result"],
            "not-exported"
        );
        assert_eq!(index["complete"], false);
        let read = read_back("down", &archive);
        assert_eq!(read["folder-abababab/a.txt"], sha256(b"whole"));
        assert!(!read.contains_key("folder-abababab/c.txt"));
    }

    /// W06: what a cancelled export leaves is an archive that reads and
    /// that nobody can take for the whole.
    #[test]
    fn an_export_stopped_by_hand_is_a_valid_archive_that_is_not_complete() {
        let mut fixture = Fixture::new();
        let large: Vec<u8> = (0..3_000_000_u32).map(|n| (n % 241) as u8).collect();
        fixture.add(1, "a.bin", &large, VersionState::Retained);
        fixture.add(2, "b.txt", b"not reached", VersionState::Retained);
        let (archive, report, index) = fixture.export(&Selection::Current, Some(1));
        assert_eq!(report.stopped.as_deref(), Some("the export was cancelled"));
        assert!(!report.complete());
        assert_eq!(index["complete"], false);
        assert_eq!(
            entry(&index, "folder-abababab/a.bin")["result"],
            "incomplete"
        );
        assert_eq!(
            entry(&index, "folder-abababab/b.txt")["result"],
            "not-exported"
        );
        let read = read_back("stopped", &archive);
        assert!(read.contains_key("folder-abababab/a.bin.bakkit-incomplete.txt"));
        assert!(read.contains_key(INDEX_NAME));
    }

    /// W12, the lease's side: an export that no lease covered to its end
    /// is whole as far as its files go, and says what it lacked.
    #[test]
    fn an_export_without_a_lease_for_all_of_it_says_so() {
        let mut fixture = Fixture::new();
        fixture.add(1, "a.txt", b"whole", VersionState::Retained);
        let plan = fixture.plan(&Selection::Current);
        let header = IndexHeader::new(String::new(), String::new(), &Selection::Current, 0, 1, 1);
        let mut exporter = Exporter::new(header, plan.items, plan.left_out);
        exporter.note_unprotected();
        while let Step::More(_) = exporter.step(&fixture.repository, &mut fixture.store) {}
        assert!(exporter.report().unprotected);
        assert!(exporter.report().complete());
        assert_eq!(exporter.index()["read_lease_for_the_whole_export"], false);
        assert_eq!(exporter.index()["complete"], true);
    }

    /// W05, the archive's side: a name from a backup cannot leave the
    /// folder the archive is opened in or break the tool's listing.
    #[test]
    fn names_that_a_zip_tool_could_misread_are_made_plain() {
        let mut fixture = Fixture::new();
        fixture.add(1, "a\\..\\b.txt", b"backslashes", VersionState::Retained);
        fixture.add(
            2,
            "line\nbreak\t.txt",
            b"control characters",
            VersionState::Retained,
        );
        fixture.add(
            3,
            "bakkit-export-index.json",
            b"a file of that name",
            VersionState::Retained,
        );
        let plan = fixture.plan(&Selection::Current);
        let paths: Vec<&str> = plan
            .items
            .iter()
            .map(|item| item.archive_path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "folder-abababab/a_.._b.txt",
                "folder-abababab/line_break_.txt",
                "folder-abababab/bakkit-export-index.json"
            ]
        );
        for path in paths {
            assert_eq!(ZipWriter::check_name(path), Ok(()));
        }
        let (archive, report, _) = fixture.export(&Selection::Current, None);
        assert!(report.complete());
        assert_eq!(read_back("names", &archive).len(), 4);
    }

    #[test]
    fn chosen_versions_of_one_file_do_not_overwrite_each_other() {
        let mut fixture = Fixture::new();
        fixture.add(1, "a.txt", b"one", VersionState::Retained);
        fixture.add(1, "a.txt", b"two", VersionState::Retained);
        let chosen = Selection::Versions(vec![Hex([1; 16]), Hex([2; 16]), Hex([9; 16])]);
        let plan = fixture.plan(&chosen);
        let paths: Vec<&str> = plan
            .items
            .iter()
            .map(|item| item.archive_path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "folder-abababab/a.txt",
                "_history/folder-abababab/a (v1 kept).txt"
            ]
        );
        assert_eq!(plan.items[0].version.commit_seq, 2);
        assert_eq!(plan.left_out.len(), 1);
        assert_eq!(plan.left_out[0].version_id, "09".repeat(16));
    }

    /// W04: archives of a bounded size that are each whole by themselves.
    #[test]
    fn a_plan_is_cut_into_archives_of_a_bounded_size_in_order() {
        let mut fixture = Fixture::new();
        for (file, size) in [(1, 40), (2, 40), (3, 500), (4, 10), (5, 10), (6, 90)] {
            fixture.add(
                file,
                &format!("f{file}"),
                &vec![file; size],
                VersionState::Retained,
            );
        }
        let plan = fixture.plan(&Selection::Current);
        assert_eq!(plan.bytes(), 690);
        assert_eq!(plan.batches(100), [0..2, 2..3, 3..5, 5..6]);
        let whole = plan.batches(u64::MAX);
        assert_eq!((whole.len(), whole[0].clone()), (1, 0..6));
        assert_eq!(plan.batches(0).len(), 6);

        let header = IndexHeader::new(String::new(), String::new(), &Selection::Current, 0, 0, 0);
        let index = plan.index(&header, 100);
        assert_eq!(index["archives"].as_array().unwrap().len(), 4);
        assert_eq!(index["archives"][2]["files"], 2);
        let entries = index["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 6);
        assert_eq!(entries[2]["archive"], 2);
        assert_eq!(entries[5]["path"], "folder-abababab/f6");
        let none = ExportPlan::default().batches(100);
        assert_eq!((none.len(), none[0].clone()), (1, 0..0));
    }
}
