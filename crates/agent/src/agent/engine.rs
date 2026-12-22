// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the agent does with the selected folders (ADR 0011, sections 7 to
//! 9): a rescan compares a root with what was last backed up and queues
//! what differs; the queue is worked off against the server, or into the
//! spool while the server cannot be reached; the spool is sent when it can.
//!
//! Nothing here keeps time or talks to the desktop. The caller says what
//! time it is and hands over the connection, if there is one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use bakkit_core::{
    BackupError, FileEntry, FileId, OsRandom, RandomSource, Repository, RootId, content_sha256,
};
use bakkit_protocol::{CommittedVersion, VersionEntry, VersionState};

use super::local_state::{
    DirtyRecord, FileRecord, LocalState, RecordedContent, RootRecord, SpoolEntry, StateError,
};
use super::spool::{Spool, SpoolError};
use crate::activity::Activity;
use crate::commit_batch::CommitBatch;
use crate::tree_listing::{Found, FoundKind, Listing, Looked, SkipReason, list, look};
use bakkit_client::Connection;
use bakkit_client::FetchError;
use bakkit_client::{RepositoryIdentity, UploadError};

/// The agent's waiting times, in seconds. Tests shorten them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timing {
    /// A changed path is looked at once it has been quiet for this long.
    pub quiet: i64,
    /// A path that never gets quiet is looked at after this long anyway.
    pub latest: i64,
    /// A missing path is recorded as deleted when it is still missing
    /// after this long.
    pub deletion_grace: i64,
    /// Pauses before a file that changed while it was read is read again.
    pub changed_while_read: [i64; 2],
    /// How long a path that keeps failing is left alone.
    pub troubled_path: i64,
    /// How long a path waits for a root that is unavailable, for room in
    /// the spool or for the server.
    pub blocked: i64,
    pub rescan_every: i64,
    pub lifecycle_every: i64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            quiet: 2,
            latest: 60,
            deletion_grace: 30,
            changed_while_read: [5, 30],
            troubled_path: 600,
            blocked: 60,
            rescan_every: 3600,
            lifecycle_every: 900,
        }
    }
}

/// Paths looked at in one call, so that a call returns in bounded time and
/// the caller can answer a request to quit or to pause.
const PATHS_PER_CALL: usize = 2000;
/// File content read for upload in one call. Past it the call ends after
/// the file it is at: a call of many large files would otherwise last as
/// long as all of them take to send.
const BYTES_PER_CALL: u64 = 256 * 1024 * 1024;
const SPOOL_ENTRIES_PER_CALL: usize = 500;

/// Kinds of issues the engine reports.
/// The kinds of issue the agent reports, as `Issue::kind` names them.
pub mod issue {
    pub const ROOT_UNAVAILABLE: &str = "root-unavailable";
    pub const UNREADABLE: &str = "unreadable";
    pub const NOT_BACKED_UP: &str = "not-backed-up";
    pub const FILE_CHANGING: &str = "file-changing";
    pub const FILE_UNREADABLE: &str = "file-unreadable";
    pub const FILE_FAILED: &str = "file-failed";
    pub const MISSED_VERSIONS: &str = "missed-versions";
    pub const SPOOL_DAMAGED: &str = "spool-damaged";
    pub const VERSIONS_LEAVING: &str = "versions-leaving";
    pub const SERVER_WENT_BACK: &str = "server-went-back";
    pub const QUOTA: &str = "quota";
    pub const WATCH_LIMIT: &str = "watch-limit";
    pub const ERROR: &str = "error";
}

/// The repository and, when the server can be reached, the way to it.
pub(crate) struct Link<'l, 'c> {
    pub(crate) repository: &'l Repository,
    pub(crate) identity: RepositoryIdentity,
    pub(crate) connection: Option<&'l mut Connection<'c>>,
}

/// Why work against the server stopped.
#[derive(Debug)]
pub(crate) enum Trouble {
    /// No answer, or the server's own failure: it may pass.
    Unreachable(FetchError),
    Quota {
        required_bytes: u64,
        available_bytes: u64,
    },
    /// The disk under the server's storage is full, which it does not
    /// give numbers for.
    StorageUnavailable,
    /// The server does not take this device's key or the account's state
    /// forbids writing.
    Refused,
    Other(String),
}

#[derive(Debug, Default)]
pub(crate) struct Progress {
    pub(crate) versions_committed: u64,
    pub(crate) versions_captured: u64,
    pub(crate) trouble: Option<Trouble>,
    /// There is more to do right away.
    pub(crate) more: bool,
}

#[derive(Debug)]
pub(crate) enum Scan {
    /// The directories below the root, for the watcher.
    Done(Vec<PathBuf>),
    Unavailable,
}

pub(crate) struct Engine {
    pub(crate) state: LocalState,
    spool: Spool,
    pub(crate) spool_budget: u64,
    own_directories: Vec<PathBuf>,
    pub(crate) timing: Timing,
    /// Shared with whoever shows what the agent does and tells it to stop.
    pub(crate) activity: Activity,
}

/// What becomes of a queue entry once its version is committed.
enum Pending {
    Stored {
        dirty: DirtyRecord,
        record: FileRecord,
    },
    Deleted {
        dirty: DirtyRecord,
    },
    Replayed {
        entry: SpoolEntry,
    },
}

impl Engine {
    pub(crate) fn new(
        state: LocalState,
        spool_directory: PathBuf,
        spool_budget: u64,
        own_directories: Vec<PathBuf>,
        timing: Timing,
    ) -> Result<Self, StateError> {
        let engine = Self {
            state,
            spool: Spool::new(spool_directory),
            spool_budget,
            own_directories,
            timing,
            activity: Activity::default(),
        };
        engine.sweep_spool()?;
        Ok(engine)
    }

    /// Removes spool files no captured version names.
    fn sweep_spool(&self) -> Result<(), StateError> {
        let mut known = HashSet::new();
        for entry in self.state.spool_entries(usize::MAX >> 1)? {
            for (object_type, id) in self.state.spool_objects(entry.spool_seq)? {
                if let Some(id) = bakkit_core::ObjectId::from_parts(object_type, &id) {
                    known.insert(self.spool.path_of(&id));
                }
            }
        }
        // A directory that cannot be listed is found again by the capture
        // that needs it.
        let _ = self.spool.sweep(|path| known.contains(path));
        Ok(())
    }

    /// Whether a root's directory can be trusted to show what exists.
    pub(crate) fn unavailable(&self, root: &RootRecord) -> Result<Option<String>, StateError> {
        // A link where the folder was is not the folder that was selected.
        match fs::symlink_metadata(&root.path) {
            Ok(metadata) if !metadata.is_dir() => {
                return Ok(Some("there is no folder at this place any more".to_owned()));
            }
            Ok(_) => {}
            Err(error) => return Ok(Some(error.to_string())),
        }
        let mut entries = match fs::read_dir(&root.path) {
            Ok(entries) => entries,
            Err(error) => return Ok(Some(error.to_string())),
        };
        let known = self.state.count_files(root.root_id)?;
        match entries.next() {
            Some(Err(error)) => Ok(Some(error.to_string())),
            // A drive that is not mounted shows the place of its files as
            // an empty directory.
            None if known > 0 && !root.empty_confirmed => Ok(Some(format!(
                "the folder is empty, and the last backup had {known} files in it; \
                 nothing is recorded as deleted until you confirm that they are gone"
            ))),
            None => Ok(None),
            Some(Ok(_)) => {
                if root.empty_confirmed {
                    self.state.set_empty_confirmed(root.root_id, false)?;
                }
                Ok(None)
            }
        }
    }

    /// Lists a root and queues every path that differs from its record,
    /// and every recorded path that is gone if the listing saw everything.
    pub(crate) fn rescan(&mut self, root: &RootRecord, now: i64) -> Result<Scan, StateError> {
        if let Some(reason) = self.unavailable(root)? {
            self.state
                .state_issue(issue::ROOT_UNAVAILABLE, &root.path, &reason, now)?;
            return Ok(Scan::Unavailable);
        }
        let mut listing = Listing::excluding(self.own_directories.clone());
        if let Err(error) = list(Path::new(&root.path), "", &mut listing) {
            self.state
                .state_issue(issue::ROOT_UNAVAILABLE, &root.path, &error.to_string(), now)?;
            return Ok(Scan::Unavailable);
        }
        self.state.settle(issue::ROOT_UNAVAILABLE, &root.path)?;
        self.report_skipped(root, &listing, now)?;

        let mut records: HashMap<String, FileRecord> =
            self.state.files_of(root.root_id)?.into_iter().collect();
        let complete = listing.complete;
        self.state.atomically(|state| {
            for found in &listing.entries {
                let same = records
                    .remove(&found.relative_path)
                    .is_some_and(|record| looks_the_same(&record, found));
                if !same {
                    state.mark_dirty(root.root_id, &found.relative_path, now, 0, 0)?;
                }
            }
            // A directory that could not be read hides its files without
            // saying anything about them.
            if complete {
                for path in records.keys() {
                    state.mark_dirty(root.root_id, path, now, 0, 0)?;
                }
            }
            state.set_rescan(root.root_id, false)
        })?;
        Ok(Scan::Done(listing.directories))
    }

    fn report_skipped(
        &self,
        root: &RootRecord,
        listing: &Listing,
        now: i64,
    ) -> Result<(), StateError> {
        let mut unreadable = Vec::new();
        let mut unsupported = Vec::new();
        for skipped in &listing.skipped {
            match &skipped.reason {
                SkipReason::Unreadable(error) => {
                    unreadable.push(format!("{}: {error}", skipped.path.display()));
                }
                SkipReason::NameNotUtf8 | SkipReason::PathTooLong => {
                    unsupported.push(format!("{}: {}", skipped.path.display(), skipped.reason));
                }
                SkipReason::SpecialFile => {}
            }
        }
        for (kind, found) in [
            (issue::UNREADABLE, unreadable),
            (issue::NOT_BACKED_UP, unsupported),
        ] {
            match found.first() {
                Some(first) if found.len() == 1 => {
                    self.state.state_issue(kind, &root.path, first, now)?;
                }
                Some(first) => self.state.state_issue(
                    kind,
                    &root.path,
                    &format!("{first} (and {} more)", found.len() - 1),
                    now,
                )?,
                None => self.state.settle(kind, &root.path)?,
            }
        }
        Ok(())
    }

    /// Works off what is due: the spool first, then the queue.
    pub(crate) fn process(&mut self, link: Link<'_, '_>, now: i64) -> Result<Progress, StateError> {
        let Link {
            repository,
            identity,
            connection,
        } = link;
        let mut progress = Progress::default();
        match connection {
            Some(connection) => {
                let mut batch = CommitBatch::begin(identity);
                let outcome =
                    self.work_online(connection, repository, &mut batch, &mut progress, now);
                // What the batch still holds will not be committed: the
                // work stopped, or the last file read got no version. Its
                // reservations go back now instead of in a day. Trouble
                // that stopped the work is what is reported, whatever this
                // answers.
                let _ = batch.abort(connection);
                match outcome {
                    Ok(()) => {}
                    Err(Stop::State(error)) => return Err(error),
                    Err(Stop::Trouble(trouble)) => progress.trouble = Some(trouble),
                }
            }
            None => self.work_offline(repository, &mut progress, now)?,
        }
        Ok(progress)
    }

    fn work_online(
        &mut self,
        connection: &mut Connection<'_>,
        repository: &Repository,
        batch: &mut CommitBatch,
        progress: &mut Progress,
        now: i64,
    ) -> Result<(), Stop> {
        if self.state.count_spool()? > 0 {
            self.replay(connection, batch, progress, now)?;
            progress.more = true;
            return Ok(());
        }
        self.report_missed(now)?;

        // The spool is empty and the server answers: whatever kept the
        // spool from taking a capture no longer matters.
        self.state.settle(issue::FILE_FAILED, THE_SPOOL)?;

        let due = self.state.due(now, PATHS_PER_CALL)?;
        progress.more = due.len() == PATHS_PER_CALL;
        let roots = self.roots_by_id()?;
        let mut pending = Vec::new();
        let mut deletions = Vec::new();
        let mut read = 0;
        for mut dirty in due {
            if self.activity.interrupted() {
                progress.more = true;
                break;
            }
            let Some(root) = roots.get(&dirty.root_id) else {
                self.state
                    .clear_dirty(dirty.root_id, &dirty.relative_path)?;
                continue;
            };
            let Some(root) = root else {
                self.state.put_back(&dirty, now + self.timing.blocked)?;
                continue;
            };
            let path = Path::new(&root.path).join(&dirty.relative_path);
            let record = self.state.file(dirty.root_id, &dirty.relative_path)?;
            match self.examine(&path, &mut dirty, record, now)? {
                Examined::Settled => {}
                Examined::Gone(file_id) => deletions.push((dirty, file_id)),
                Examined::Changed(found, file_id) => {
                    let entry = file_entry(&dirty, file_id, &found);
                    match batch.store(connection, repository, entry, &found, &self.activity) {
                        Ok((version, manifest)) if still_as_read(&path, &found) => {
                            read += manifest.size;
                            batch.push(version);
                            pending.push(Pending::Stored {
                                record: FileRecord::of(&manifest, 0),
                                dirty,
                            });
                        }
                        Ok(_) => self.changed_while_read(dirty, &path, now)?,
                        Err(BackupError::Store(error)) => {
                            let trouble = trouble_of(error);
                            // Not the network, the quota or the key: it is
                            // this file the server did not take. It waits,
                            // so that the next round begins with the others.
                            if let Trouble::Other(text) = &trouble {
                                self.state.raise(
                                    issue::FILE_FAILED,
                                    &path_text(&path),
                                    text,
                                    now,
                                )?;
                                self.state
                                    .put_back(&dirty, now + self.timing.troubled_path)?;
                            }
                            return Err(trouble.into());
                        }
                        // Told to stop in the middle of the file: nothing
                        // is wrong with it, and it stays where it was in
                        // the queue.
                        Err(BackupError::Read(_)) if self.activity.interrupted() => {
                            progress.more = true;
                            break;
                        }
                        Err(error) => self.failed(dirty, &path, &error, now)?,
                    }
                }
            }
            if batch.is_full() {
                self.commit(connection, batch, &mut pending, progress, now)?;
            }
            if read >= BYTES_PER_CALL {
                progress.more = true;
                break;
            }
        }
        // Looked at once more, after all the reading: a root that went
        // away in the meantime made its files look deleted.
        let roots = self.roots_by_id()?;
        for (dirty, file_id) in deletions {
            if !matches!(roots.get(&dirty.root_id), Some(Some(_))) {
                self.state.put_back(&dirty, now + self.timing.blocked)?;
                continue;
            }
            batch.push(VersionEntry::Tombstone {
                version_id: random_id(),
                file_id,
                root_id: dirty.root_id,
            });
            pending.push(Pending::Deleted { dirty });
            if batch.is_full() {
                self.commit(connection, batch, &mut pending, progress, now)?;
            }
        }
        self.commit(connection, batch, &mut pending, progress, now)
    }

    /// The roots, each with `None` in place of one that is unavailable.
    fn roots_by_id(&self) -> Result<BTreeMap<RootId, Option<RootRecord>>, StateError> {
        let mut roots = BTreeMap::new();
        for root in self.state.roots()? {
            let available = self.unavailable(&root)?.is_none();
            roots.insert(root.root_id, available.then_some(root));
        }
        Ok(roots)
    }

    /// Looks at a queued path and decides what it needs. Whatever needs no
    /// version is dealt with here.
    fn examine(
        &mut self,
        path: &Path,
        dirty: &mut DirtyRecord,
        record: Option<FileRecord>,
        now: i64,
    ) -> Result<Examined, StateError> {
        let (root_id, relative_path) = (dirty.root_id, dirty.relative_path.clone());
        let found = match look(path, &relative_path) {
            Looked::Found(found) => found,
            Looked::Skipped(SkipReason::Unreadable(error)) => {
                self.state.raise(
                    issue::FILE_UNREADABLE,
                    &path_text(path),
                    &error.to_string(),
                    now,
                )?;
                self.state
                    .put_back(dirty, now + self.timing.troubled_path)?;
                return Ok(Examined::Settled);
            }
            // Nothing there to back up: for a path that was backed up, the
            // file is gone. A directory in its place also means that what
            // is below it was not seen yet.
            looked => {
                if matches!(looked, Looked::Directory) {
                    self.state.set_rescan(root_id, true)?;
                }
                let Some(record) = record else {
                    finish(&self.state, path, root_id, &relative_path)?;
                    return Ok(Examined::Settled);
                };
                let since = *dirty.missing_since.get_or_insert(now);
                if now - since < self.timing.deletion_grace {
                    self.state
                        .put_back(dirty, since + self.timing.deletion_grace)?;
                    return Ok(Examined::Settled);
                }
                return Ok(Examined::Gone(record.file_id));
            }
        };
        dirty.missing_since = None;
        let Some(record) = record else {
            let file_id = match dirty.file_id {
                Some(file_id) => file_id,
                None => {
                    let file_id = new_file_id();
                    self.state
                        .set_new_file_id(root_id, &relative_path, file_id)?;
                    dirty.file_id = Some(file_id);
                    file_id
                }
            };
            return Ok(Examined::Changed(found, file_id));
        };
        match compare(&record, &found) {
            Comparison::Same => {
                finish(&self.state, path, root_id, &relative_path)?;
                Ok(Examined::Settled)
            }
            // Saved again with the same content: no version, and the new
            // time is remembered so that the file is not read again.
            Comparison::SameContent => {
                let record = FileRecord {
                    mtime_ns: found.mtime_ns,
                    ..record
                };
                self.state.atomically(|state| {
                    state.put_file(root_id, &relative_path, &record)?;
                    finish(state, path, root_id, &relative_path)
                })?;
                Ok(Examined::Settled)
            }
            Comparison::Changed => Ok(Examined::Changed(found, record.file_id)),
        }
    }

    fn changed_while_read(
        &mut self,
        mut dirty: DirtyRecord,
        path: &Path,
        now: i64,
    ) -> Result<(), StateError> {
        let pause = self.timing.changed_while_read.get(dirty.attempts as usize);
        dirty.attempts += 1;
        match pause {
            Some(pause) => self.state.put_back(&dirty, now + pause),
            None => {
                dirty.attempts = 0;
                self.state.raise(
                    issue::FILE_CHANGING,
                    &path_text(path),
                    "the file changed every time it was read; the version on the server is \
                     an older one",
                    now,
                )?;
                self.state.put_back(&dirty, now + self.timing.troubled_path)
            }
        }
    }

    fn failed<E: std::fmt::Display>(
        &mut self,
        dirty: DirtyRecord,
        path: &Path,
        error: &BackupError<E>,
        now: i64,
    ) -> Result<(), StateError> {
        let kind = match error {
            BackupError::Read(_) => issue::FILE_UNREADABLE,
            _ => issue::FILE_FAILED,
        };
        self.state
            .raise(kind, &path_text(path), &error.to_string(), now)?;
        self.state.put_back(&dirty, now + self.timing.troubled_path)
    }

    /// Commits the batch and records what its versions were for.
    fn commit(
        &mut self,
        connection: &mut Connection<'_>,
        batch: &mut CommitBatch,
        pending: &mut Vec<Pending>,
        progress: &mut Progress,
        now: i64,
    ) -> Result<(), Stop> {
        if batch.is_empty() {
            return Ok(());
        }
        let (committed, _) = batch.commit(connection).map_err(trouble_of)?;
        if let Some(first) = committed.first() {
            self.check_commit_numbers(first.commit_seq, now)?;
        }
        let pending = std::mem::take(pending);
        debug_assert_eq!(pending.len(), committed.len());
        let orphans = self.record_commit(&pending, &committed, now)?;
        self.spool.remove(&orphans);
        progress.versions_committed += committed.len() as u64;
        Ok(())
    }

    fn record_commit(
        &mut self,
        pending: &[Pending],
        committed: &[CommittedVersion],
        now: i64,
    ) -> Result<Vec<(u8, Vec<u8>)>, StateError> {
        let root_paths: HashMap<RootId, String> = self
            .state
            .roots()?
            .into_iter()
            .map(|root| (root.root_id, root.path))
            .collect();
        let mut replayed = Vec::new();
        self.state.atomically(|state| {
            for (pending, version) in pending.iter().zip(committed) {
                match pending {
                    Pending::Stored { dirty, record } => {
                        let record = FileRecord {
                            commit_seq: version.commit_seq,
                            ..record.clone()
                        };
                        state.put_file(dirty.root_id, &dirty.relative_path, &record)?;
                        finish_below(state, &root_paths, dirty)?;
                    }
                    Pending::Deleted { dirty } => {
                        state.delete_file(dirty.root_id, &dirty.relative_path)?;
                        finish_below(state, &root_paths, dirty)?;
                    }
                    Pending::Replayed { entry } => {
                        state.set_committed(
                            entry.root_id,
                            &entry.relative_path,
                            entry.file_id,
                            version.commit_seq,
                        )?;
                        replayed.push(entry.spool_seq);
                    }
                }
            }
            if let Some(last) = committed.last() {
                state.set_integer("last_commit_seq", last.commit_seq as i64)?;
                state.set_integer("last_commit_at", now)?;
            }
            Ok(())
        })?;
        let mut orphans = Vec::new();
        for spool_seq in replayed {
            orphans.append(&mut self.state.remove_spool_entry(spool_seq)?);
        }
        Ok(orphans)
    }

    /// Sends captured versions in the order they were captured.
    fn replay(
        &mut self,
        connection: &mut Connection<'_>,
        batch: &mut CommitBatch,
        progress: &mut Progress,
        now: i64,
    ) -> Result<(), Stop> {
        let mut pending = Vec::new();
        for entry in self.state.spool_entries(SPOOL_ENTRIES_PER_CALL)? {
            if self.activity.interrupted() {
                break;
            }
            let version = match entry.manifest_id {
                None => VersionEntry::Tombstone {
                    version_id: random_id(),
                    file_id: entry.file_id,
                    root_id: entry.root_id,
                },
                Some(manifest_id) => {
                    // Read twice: once to know that every object is whole
                    // before any of them is sent, and once to send. That
                    // way one object is in memory at a time and not a
                    // whole version, which may be as large as the spool.
                    let objects = self.state.spool_objects(entry.spool_seq)?;
                    let mut whole = objects
                        .iter()
                        .all(|(object_type, id)| self.spool.load(*object_type, id).is_some());
                    for (object_type, id) in &objects {
                        if !whole {
                            break;
                        }
                        match self.spool.load(*object_type, id) {
                            Some(object) => {
                                batch.store_sealed(connection, object).map_err(trouble_of)?;
                            }
                            None => whole = false,
                        }
                    }
                    if !whole {
                        self.drop_damaged(&entry, now)?;
                        continue;
                    }
                    let Some(reference_digest) = batch.manifest_digest(manifest_id) else {
                        self.drop_damaged(&entry, now)?;
                        continue;
                    };
                    VersionEntry::Content {
                        file_id: entry.file_id,
                        root_id: entry.root_id,
                        manifest_id,
                        reference_digest,
                    }
                }
            };
            batch.push(version);
            pending.push(Pending::Replayed { entry });
            if batch.is_full() {
                self.commit(connection, batch, &mut pending, progress, now)?;
            }
        }
        self.commit(connection, batch, &mut pending, progress, now)
    }

    /// A captured version whose files are not what was written is not
    /// sent. The file is backed up as it is now.
    fn drop_damaged(&mut self, entry: &SpoolEntry, now: i64) -> Result<(), StateError> {
        let orphans = self.state.remove_spool_entry(entry.spool_seq)?;
        self.spool.remove(&orphans);
        self.state.atomically(|state| {
            state.add_missed(entry.root_id, &entry.relative_path)?;
            if let Some(record) = state.file(entry.root_id, &entry.relative_path)? {
                let record = FileRecord {
                    stale: true,
                    ..record
                };
                state.put_file(entry.root_id, &entry.relative_path, &record)?;
            }
            state.mark_dirty(entry.root_id, &entry.relative_path, now, 0, 0)?;
            state.raise(
                issue::SPOOL_DAMAGED,
                "",
                "a version captured while offline was damaged on this device and was not sent",
                now,
            )
        })
    }

    /// Says how much the spool could not hold, once the server has what it
    /// did hold.
    fn report_missed(&mut self, now: i64) -> Result<(), StateError> {
        let (changes, files) = self.state.missed()?;
        if changes == 0 {
            return Ok(());
        }
        let detail = format!(
            "{changes} {} to {files} {} {} not captured while the server could not be reached; \
             the versions in between do not exist",
            if changes == 1 { "change" } else { "changes" },
            if files == 1 { "file" } else { "files" },
            if changes == 1 { "was" } else { "were" },
        );
        self.state.atomically(|state| {
            state.raise(issue::MISSED_VERSIONS, "", &detail, now)?;
            state.clear_missed()
        })
    }

    fn work_offline(
        &mut self,
        repository: &Repository,
        progress: &mut Progress,
        now: i64,
    ) -> Result<(), StateError> {
        let due = self.state.due(now, PATHS_PER_CALL)?;
        progress.more = due.len() == PATHS_PER_CALL;
        let roots = self.roots_by_id()?;
        for mut dirty in due {
            if self.activity.interrupted() {
                progress.more = true;
                break;
            }
            let Some(root) = roots.get(&dirty.root_id) else {
                self.state
                    .clear_dirty(dirty.root_id, &dirty.relative_path)?;
                continue;
            };
            let Some(root) = root else {
                self.state.put_back(&dirty, now + self.timing.blocked)?;
                continue;
            };
            let path = Path::new(&root.path).join(&dirty.relative_path);
            let record = self.state.file(dirty.root_id, &dirty.relative_path)?;
            match self.examine(&path, &mut dirty, record, now)? {
                Examined::Settled => {}
                Examined::Gone(file_id) => {
                    // Only if the root is still there after the look.
                    if self.unavailable(root)?.is_some() {
                        self.state.put_back(&dirty, now + self.timing.blocked)?;
                        continue;
                    }
                    let entry = SpoolEntry {
                        spool_seq: 0,
                        root_id: dirty.root_id,
                        relative_path: dirty.relative_path.clone(),
                        file_id,
                        manifest_id: None,
                    };
                    self.state.atomically(|state| {
                        state.add_spool_entry(&entry, &[], now)?;
                        state.delete_file(entry.root_id, &entry.relative_path)?;
                        finish(state, &path, entry.root_id, &entry.relative_path)
                    })?;
                    progress.versions_captured += 1;
                }
                Examined::Changed(found, file_id) => {
                    if self.capture(repository, dirty, &path, &found, file_id, now)? {
                        progress.versions_captured += 1;
                    }
                }
            }
        }
        Ok(())
    }

    /// Captures one changed file into the spool, if it fits.
    fn capture(
        &mut self,
        repository: &Repository,
        mut dirty: DirtyRecord,
        path: &Path,
        found: &Found,
        file_id: FileId,
        now: i64,
    ) -> Result<bool, StateError> {
        let room = self.spool_budget.saturating_sub(self.state.spool_bytes()?);
        let size = match found.kind {
            FoundKind::File { size } => size,
            FoundKind::Symlink { .. } => 0,
        };
        let captured = if size > room {
            Err(BackupError::Store(SpoolError::Full))
        } else {
            self.spool.capture(
                repository,
                file_entry(&dirty, file_id, found),
                found,
                room,
                &self.activity,
            )
        };
        let captured = match captured {
            Ok(captured) if still_as_read(path, found) => captured,
            Ok(captured) => {
                self.discard(&captured.objects)?;
                self.changed_while_read(dirty, path, now)?;
                return Ok(false);
            }
            Err(BackupError::Store(SpoolError::Full)) => {
                // Each state of the file that did not fit is one missed
                // change, however often it is looked at.
                let state_of_file = (size, found.mtime_ns);
                if dirty.uncaptured != Some(state_of_file) {
                    dirty.uncaptured = Some(state_of_file);
                    self.state.add_missed(dirty.root_id, &dirty.relative_path)?;
                }
                self.state.put_back(&dirty, now + self.timing.blocked)?;
                return Ok(false);
            }
            Err(BackupError::Store(SpoolError::Io(error))) => {
                self.state
                    .raise(issue::FILE_FAILED, THE_SPOOL, &error.to_string(), now)?;
                self.state.put_back(&dirty, now + self.timing.blocked)?;
                return Ok(false);
            }
            Err(BackupError::Read(_)) if self.activity.interrupted() => return Ok(false),
            Err(error) => {
                self.failed(dirty, path, &error, now)?;
                return Ok(false);
            }
        };
        let entry = SpoolEntry {
            spool_seq: 0,
            root_id: dirty.root_id,
            relative_path: dirty.relative_path.clone(),
            file_id,
            manifest_id: Some(captured.manifest_id),
        };
        let record = FileRecord::of(&captured.manifest, 0);
        self.state.atomically(|state| {
            state.add_spool_entry(&entry, &captured.objects, now)?;
            state.put_file(entry.root_id, &entry.relative_path, &record)?;
            finish(state, path, entry.root_id, &entry.relative_path)?;
            // The spool took a capture: whatever kept it from that is over.
            state.settle(issue::FILE_FAILED, THE_SPOOL)
        })?;
        Ok(true)
    }

    /// Removes what a capture wrote that no recorded version names.
    fn discard(&mut self, objects: &[(bakkit_core::ObjectId, u64)]) -> Result<(), StateError> {
        let mut recorded = HashSet::new();
        for (id, _) in objects {
            if self.state.spool_has_object(id, 0)? {
                recorded.insert(*id);
            }
        }
        self.spool.discard(objects, |id| recorded.contains(id));
        Ok(())
    }

    /// Reads what the server says about the repository's versions: how many
    /// are on their way out, and whether anything happened to them since
    /// the last look.
    pub(crate) fn check_lifecycle(
        &mut self,
        connection: &mut Connection<'_>,
        now: i64,
    ) -> Result<Option<Trouble>, StateError> {
        let status = match connection.lifecycle() {
            Ok(status) => status,
            Err(error) => return Ok(Some(Trouble::of(error))),
        };
        if let (Some(commit), Some(event)) = (status.last_commit_seq, status.last_event_id) {
            self.check_server_record(commit, event, now)?;
        }
        let last_seen = self.state.integer("last_event_id")?.unwrap_or(0) as u64;
        let events = match connection.events_after(last_seen) {
            Ok(events) => events,
            Err(error) => return Ok(Some(Trouble::of(error))),
        };
        if let Some(last) = events.last() {
            let versions = match connection.all_versions() {
                Ok(versions) => versions,
                Err(error) => return Ok(Some(Trouble::of(error))),
            };
            let states: Vec<_> = versions
                .iter()
                .map(|version| (version.commit_seq, version.state))
                .collect();
            self.versions_changed(&states, now)?;
            self.state
                .set_integer("last_event_id", last.event_id as i64)?;
        }
        let pending = status.versions.pending;
        self.state.set_integer("pending_versions", pending as i64)?;
        match status.versions.next_eligible_at {
            Some(at) => self.state.set_integer("next_removal_at", at)?,
            None => self.state.remove("next_removal_at")?,
        }
        if pending == 0 {
            self.state.settle(issue::VERSIONS_LEAVING, "")?;
        } else {
            let detail = format!(
                "{pending} {} waiting to be removed from the server",
                if pending == 1 {
                    "version is"
                } else {
                    "versions are"
                }
            );
            self.state
                .state_issue(issue::VERSIONS_LEAVING, "", &detail, now)?;
        }
        Ok(None)
    }

    /// Compares how far the server's record goes with what this device
    /// committed and read (threat model, section 5).
    fn check_server_record(&mut self, commit: u64, event: u64, now: i64) -> Result<(), StateError> {
        let own_commit = self.state.integer("last_commit_seq")?.unwrap_or(0) as u64;
        let own_event = self.state.integer("last_event_id")?.unwrap_or(0) as u64;
        if commit >= own_commit && event >= own_event {
            return Ok(());
        }
        // Later events are read from where the server is now, and none
        // that this device has not read yet is passed over.
        self.state
            .set_integer("last_event_id", event.min(own_event) as i64)?;
        let what = format!(
            "the server's record ends at commit {commit} and event {event}; this device had \
             seen commit {own_commit} and event {own_event}"
        );
        self.server_went_back(commit.min(own_commit), &what, now)
    }

    /// A commit number this device had before comes again only from a
    /// server that went back. Checked before the new versions are recorded,
    /// which would otherwise share their numbers with records of versions
    /// the server lost.
    fn check_commit_numbers(&mut self, first: u64, now: i64) -> Result<(), StateError> {
        let own = self.state.integer("last_commit_seq")?.unwrap_or(0) as u64;
        if first > own {
            return Ok(());
        }
        let what = format!("the server gave out commit {first} again; this device had made {own}");
        // How far the server's events go is not known here: they are read
        // again from the first, which also keeps the next lifecycle check
        // from taking the same rollback for another one.
        self.state.set_integer("last_event_id", 0)?;
        self.server_went_back(first.saturating_sub(1), &what, now)
    }

    /// The server went back, to a copy of itself or by losing its latest
    /// writes, and gives the numbers after `kept` out again. No current
    /// record may keep one of them: the files they were for are backed up
    /// anew, as those of stale records are already.
    fn server_went_back(&mut self, kept: u64, what: &str, now: i64) -> Result<(), StateError> {
        let lost = self
            .state
            .mark_stale_unless(&|commit_seq| commit_seq <= kept)?;
        for (root_id, path) in &lost {
            self.state.mark_dirty(*root_id, path, now, 0, 0)?;
        }
        self.state.set_integer("last_commit_seq", kept as i64)?;
        let detail = match lost.len() {
            0 => what.to_owned(),
            1 => format!("{what}; 1 file is backed up again"),
            files => format!("{what}; {files} files are backed up again"),
        };
        self.state.raise(issue::SERVER_WENT_BACK, "", &detail, now)
    }

    /// Marks the records whose version is leaving the server and queues
    /// their paths: such a version is no backup of the file as it is now.
    /// `versions` is every version the server lists, with its state.
    pub(crate) fn versions_changed(
        &mut self,
        versions: &[(u64, VersionState)],
        now: i64,
    ) -> Result<u64, StateError> {
        let staying: HashSet<u64> = versions
            .iter()
            .filter(|(_, state)| matches!(state, VersionState::Retained | VersionState::Held))
            .map(|(commit_seq, _)| *commit_seq)
            .collect();
        let leaving = self
            .state
            .mark_stale_unless(&|commit_seq| staying.contains(&commit_seq))?;
        for (root_id, path) in &leaving {
            self.state.mark_dirty(*root_id, path, now, 0, 0)?;
        }
        Ok(leaving.len() as u64)
    }
}

enum Examined {
    /// Nothing to commit for the path now.
    Settled,
    /// New or other content, with the file ID its version gets.
    Changed(Found, FileId),
    /// A recorded file that is gone for longer than the grace period.
    Gone(FileId),
}

enum Comparison {
    Same,
    SameContent,
    Changed,
}

/// What a rescan can tell without reading: the record and the entry agree
/// in kind, size, mode and time.
fn looks_the_same(record: &FileRecord, found: &Found) -> bool {
    if record.stale || record.mode != found.mode {
        return false;
    }
    match (&record.content, &found.kind) {
        (RecordedContent::Symlink { target }, FoundKind::Symlink { target: now }) => target == now,
        (RecordedContent::File { size, .. }, FoundKind::File { size: now }) => {
            size == now && record.mtime_ns == found.mtime_ns
        }
        _ => false,
    }
}

/// The rule of `backup_tree`: with another time and the same size the
/// content decides. A file that cannot be read counts as changed, so that
/// the backup of it fails where failures are reported.
fn compare(record: &FileRecord, found: &Found) -> Comparison {
    if looks_the_same(record, found) {
        return Comparison::Same;
    }
    if record.stale || record.mode != found.mode {
        return Comparison::Changed;
    }
    match (&record.content, &found.kind) {
        (RecordedContent::File { size, sha256 }, FoundKind::File { size: now }) if size == now => {
            let same = File::open(&found.path)
                .and_then(content_sha256)
                .is_ok_and(|hash| hash == *sha256);
            if same {
                Comparison::SameContent
            } else {
                Comparison::Changed
            }
        }
        _ => Comparison::Changed,
    }
}

/// What a failure of the spool itself is reported about.
const THE_SPOOL: &str = "the spool";

/// A queued path is dealt with: it leaves the queue, and what was said
/// about its file is no longer so.
fn finish(
    state: &LocalState,
    path: &Path,
    root_id: RootId,
    relative_path: &str,
) -> Result<(), StateError> {
    state.clear_dirty(root_id, relative_path)?;
    let subject = path_text(path);
    for kind in [
        issue::FILE_CHANGING,
        issue::FILE_UNREADABLE,
        issue::FILE_FAILED,
    ] {
        state.settle(kind, &subject)?;
    }
    Ok(())
}

/// [`finish`] for a path whose root is looked up. Removing a root ends the
/// issues about its files, so there is nothing to end for one that is gone.
fn finish_below(
    state: &LocalState,
    root_paths: &HashMap<RootId, String>,
    dirty: &DirtyRecord,
) -> Result<(), StateError> {
    match root_paths.get(&dirty.root_id) {
        Some(root) => finish(
            state,
            &Path::new(root).join(&dirty.relative_path),
            dirty.root_id,
            &dirty.relative_path,
        ),
        None => state.clear_dirty(dirty.root_id, &dirty.relative_path),
    }
}

/// Whether the path is still what was seen before it was read. A file
/// written to in between has another size or time; one replaced by a new
/// file as well.
fn still_as_read(path: &Path, before: &Found) -> bool {
    matches!(look(path, &before.relative_path), Looked::Found(after) if after == *before)
}

fn file_entry(dirty: &DirtyRecord, file_id: FileId, found: &Found) -> FileEntry {
    FileEntry {
        root_id: dirty.root_id,
        file_id,
        relative_path: dirty.relative_path.clone(),
        mode: found.mode,
        mtime_ns: found.mtime_ns,
    }
}

fn path_text(path: &Path) -> String {
    path.display().to_string()
}

fn random_id() -> [u8; 16] {
    let mut id = [0; 16];
    OsRandom.fill(&mut id);
    id
}

fn new_file_id() -> FileId {
    FileId::from_bytes(random_id())
}

enum Stop {
    State(StateError),
    Trouble(Trouble),
}

impl From<StateError> for Stop {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}

impl From<Trouble> for Stop {
    fn from(trouble: Trouble) -> Self {
        Self::Trouble(trouble)
    }
}

fn trouble_of(error: UploadError) -> Trouble {
    match error {
        UploadError::Server(error) => Trouble::of(error),
        other => Trouble::Other(other.to_string()),
    }
}

impl Trouble {
    pub(crate) fn of(error: FetchError) -> Self {
        match &error {
            FetchError::QuotaExceeded {
                required_bytes,
                available_bytes,
            } => Self::Quota {
                required_bytes: *required_bytes,
                available_bytes: *available_bytes,
            },
            _ if error.is_refusal("STORAGE_UNAVAILABLE") => Self::StorageUnavailable,
            FetchError::Transport(_) | FetchError::Status(500..=599) => Self::Unreachable(error),
            FetchError::Refused { status, .. } if *status >= 500 => Self::Unreachable(error),
            FetchError::Refused {
                status: 401 | 403, ..
            } => Self::Refused,
            _ if error.is_refusal("KEY_NOT_AUTHORIZED")
                || error.is_refusal("ACCOUNT_STATE_FORBIDS") =>
            {
                Self::Refused
            }
            _ => Self::Other(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use bakkit_core::{AccountId, RepositoryId, RepositorySecrets};

    use super::*;
    use crate::agent::roots::add_root;
    use crate::agent::testing::Scratch;

    /// An engine with no server: what it does while offline.
    struct Offline {
        scratch: Scratch,
        engine: Engine,
        repository: Repository,
    }

    impl Offline {
        fn new(label: &str) -> Self {
            let scratch = Scratch::new(label);
            let state_directory = scratch.directory("home/.local/state/bakkit");
            let state = LocalState::open(&state_directory.join("agent.db")).unwrap();
            let engine = Engine::new(
                state,
                scratch.directory("home/.local/state/bakkit/spool"),
                1024 * 1024,
                vec![state_directory],
                Timing::default(),
            )
            .unwrap();
            let repository = Repository::new(
                AccountId::from_bytes([1; 16]),
                RepositoryId::from_bytes([2; 16]),
                &RepositorySecrets::generate(&mut OsRandom),
            );
            Self {
                scratch,
                engine,
                repository,
            }
        }

        fn root(&mut self, name: &str) -> RootRecord {
            let path = self.scratch.directory(name);
            add_root(&self.engine.state, &path, &[], 0).unwrap()
        }

        fn work(&mut self, now: i64) -> Progress {
            let link = Link {
                repository: &self.repository,
                identity: RepositoryIdentity {
                    repository_id: RepositoryId::from_bytes([2; 16]),
                    epoch: 1,
                },
                connection: None,
            };
            self.engine.process(link, now).unwrap()
        }

        fn recorded(&self, root: &RootRecord) -> Vec<(String, RecordedContent)> {
            self.engine
                .state
                .files_of(root.root_id)
                .unwrap()
                .into_iter()
                .map(|(path, record)| (path, record.content))
                .collect()
        }
    }

    /// Records of `kept.txt` at commit 3 and `lost.txt` at commit 5, the
    /// last this device made.
    fn two_commits(offline: &mut Offline) -> RootRecord {
        let root = offline.root("selected");
        for (path, commit_seq) in [("kept.txt", 3), ("lost.txt", 5)] {
            let record = FileRecord {
                file_id: FileId::from_bytes([commit_seq as u8; 16]),
                content: RecordedContent::File {
                    size: 1,
                    sha256: [0; 32],
                },
                mode: 0o644,
                mtime_ns: 1,
                commit_seq,
                stale: false,
            };
            offline
                .engine
                .state
                .put_file(root.root_id, path, &record)
                .unwrap();
        }
        offline
            .engine
            .state
            .set_integer("last_commit_seq", 5)
            .unwrap();
        root
    }

    fn stale(offline: &Offline, root: &RootRecord, path: &str) -> bool {
        let record = offline.engine.state.file(root.root_id, path).unwrap();
        record.unwrap().stale
    }

    /// Threat model, section 5: a commit number this device had before
    /// comes again only from a server that went back.
    #[test]
    fn a_full_disk_of_the_server_is_not_taken_for_an_unreachable_server() {
        let refused = |code: &str| {
            Trouble::of(FetchError::Refused {
                status: 507,
                code: code.to_owned(),
            })
        };
        assert!(matches!(
            refused("STORAGE_UNAVAILABLE"),
            Trouble::StorageUnavailable
        ));
        assert!(matches!(refused("SOMETHING"), Trouble::Unreachable(_)));
    }

    #[test]
    fn a_commit_number_given_again_queues_what_the_server_lost() {
        let mut offline = Offline::new("given-again");
        let root = two_commits(&mut offline);
        let queued = offline.engine.state.count_dirty().unwrap();

        offline.engine.check_commit_numbers(6, 100).unwrap();
        assert!(offline.engine.state.issues().unwrap().is_empty());

        offline.engine.check_commit_numbers(4, 100).unwrap();
        assert!(!stale(&offline, &root, "kept.txt"));
        assert!(stale(&offline, &root, "lost.txt"));
        assert_eq!(offline.engine.state.count_dirty().unwrap(), queued + 1);
        assert_eq!(
            offline.engine.state.integer("last_commit_seq").unwrap(),
            Some(3)
        );
        assert_eq!(
            offline.engine.state.integer("last_event_id").unwrap(),
            Some(0)
        );
        let issues = offline.engine.state.issues().unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, issue::SERVER_WENT_BACK);
        assert_eq!(
            issues[0].detail,
            "the server gave out commit 4 again; this device had made 5; 1 file is backed up again"
        );
    }

    /// Threat model, section 5: a server whose record ends before what this
    /// device committed or read went back.
    #[test]
    fn a_server_record_behind_this_device_queues_what_the_server_lost() {
        let mut offline = Offline::new("behind");
        let root = two_commits(&mut offline);
        offline
            .engine
            .state
            .set_integer("last_event_id", 9)
            .unwrap();

        offline.engine.check_server_record(5, 9, 100).unwrap();
        offline.engine.check_server_record(8, 12, 100).unwrap();
        assert!(offline.engine.state.issues().unwrap().is_empty());

        // Only the events went back: nothing is lost that this device made.
        offline.engine.check_server_record(5, 7, 100).unwrap();
        assert!(!stale(&offline, &root, "lost.txt"));
        assert_eq!(
            offline.engine.state.integer("last_event_id").unwrap(),
            Some(7)
        );
        assert_eq!(
            offline.engine.state.issues().unwrap()[0].detail,
            "the server's record ends at commit 5 and event 7; this device had seen commit 5 \
             and event 9"
        );

        // Events this device has not read yet are read, however far the
        // server's go.
        offline.engine.check_server_record(4, 20, 200).unwrap();
        assert_eq!(
            offline.engine.state.integer("last_event_id").unwrap(),
            Some(7)
        );
        assert!(!stale(&offline, &root, "kept.txt"));
        assert!(stale(&offline, &root, "lost.txt"));
        assert_eq!(
            offline.engine.state.integer("last_commit_seq").unwrap(),
            Some(4)
        );
        let issues = offline.engine.state.issues().unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].count, 2);
        assert_eq!(
            issues[0].detail,
            "the server's record ends at commit 4 and event 20; this device had seen commit 5 \
             and event 7; 1 file is backed up again"
        );
    }

    #[test]
    fn a_link_is_backed_up_as_a_link_and_what_it_points_to_is_never_read() {
        let mut offline = Offline::new("links");
        let root = offline.root("selected");
        let outside = offline.scratch.directory("not-selected");
        let secret = vec![b'S'; 300_000];
        fs::write(outside.join("secret.txt"), &secret).unwrap();
        fs::write(outside.join("more.txt"), "more").unwrap();
        let selected = Path::new(&root.path);
        fs::write(selected.join("mine.txt"), "mine").unwrap();
        symlink(outside.join("secret.txt"), selected.join("to-file")).unwrap();
        symlink(&outside, selected.join("to-directory")).unwrap();
        symlink("/nonexistent/anywhere", selected.join("dangling")).unwrap();

        assert!(matches!(
            offline.engine.rescan(&root, 10).unwrap(),
            Scan::Done(_)
        ));
        assert_eq!(offline.work(10).versions_captured, 4);
        let link = |target: &Path| RecordedContent::Symlink {
            target: target.as_os_str().as_encoded_bytes().to_vec(),
        };
        let recorded = offline.recorded(&root);
        assert_eq!(
            recorded
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["dangling", "mine.txt", "to-directory", "to-file"]
        );
        assert_eq!(recorded[0].1, link(Path::new("/nonexistent/anywhere")));
        assert_eq!(recorded[2].1, link(&outside));
        assert_eq!(recorded[3].1, link(&outside.join("secret.txt")));
        // Nothing of the size of what the links point to was stored.
        assert!(offline.engine.state.spool_bytes().unwrap() < 10_000);
    }

    /// F05 for a path that is looked at on its own: a folder that was
    /// backed up is replaced by a link to a folder with files of the same
    /// names.
    #[test]
    fn a_link_that_replaced_a_folder_brings_nothing_from_where_it_points() {
        let mut offline = Offline::new("replaced");
        let root = offline.root("selected");
        let selected = Path::new(&root.path);
        fs::create_dir_all(selected.join("sub/deeper")).unwrap();
        fs::write(selected.join("sub/deeper/notes.txt"), "mine").unwrap();
        assert!(matches!(
            offline.engine.rescan(&root, 10).unwrap(),
            Scan::Done(_)
        ));
        assert_eq!(offline.work(10).versions_captured, 1);

        let outside = offline.scratch.directory("not-selected");
        fs::create_dir(outside.join("deeper")).unwrap();
        fs::write(outside.join("deeper/notes.txt"), vec![b'S'; 300_000]).unwrap();
        fs::remove_dir_all(selected.join("sub")).unwrap();
        symlink(&outside, selected.join("sub")).unwrap();
        // A change of the file is announced before anything looks at the
        // folder again, and then the rescan comes.
        offline
            .engine
            .state
            .mark_dirty(root.root_id, "sub/deeper/notes.txt", 20, 0, 0)
            .unwrap();
        offline.work(20);
        assert!(matches!(
            offline.engine.rescan(&root, 21).unwrap(),
            Scan::Done(_)
        ));
        offline.work(21);
        offline.work(60);

        // The link is backed up as a link, the file below the folder is
        // gone, and nothing of the size of the other file was stored.
        let recorded = offline.recorded(&root);
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        assert_eq!(recorded[0].0, "sub");
        assert!(matches!(recorded[0].1, RecordedContent::Symlink { .. }));
        assert!(offline.engine.state.spool_bytes().unwrap() < 10_000);

        // The same for the selected folder itself.
        fs::remove_file(selected.join("sub")).unwrap();
        fs::remove_dir(selected).unwrap();
        symlink(&outside, selected).unwrap();
        assert!(matches!(
            offline.engine.rescan(&root, 70).unwrap(),
            Scan::Unavailable
        ));
        assert_eq!(offline.recorded(&root).len(), 1);
    }

    #[test]
    fn the_agents_own_files_are_not_backed_up_with_the_folder_they_are_in() {
        let mut offline = Offline::new("own");
        // The whole home directory is selected, state directory included.
        let root = offline.root("home");
        let home = Path::new(&root.path);
        fs::write(home.join("letter.txt"), "dear").unwrap();
        fs::write(home.join(".local/state/other-app.txt"), "not ours").unwrap();

        for round in 0..5 {
            assert!(matches!(
                offline.engine.rescan(&root, round).unwrap(),
                Scan::Done(_)
            ));
            offline.work(round);
        }
        let recorded = offline.recorded(&root);
        assert_eq!(
            recorded
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            [".local/state/other-app.txt", "letter.txt"]
        );
        // A backup of the spool would grow the spool: it stays as it was
        // after the first round.
        assert_eq!(offline.engine.state.count_spool().unwrap(), 2);
        assert_eq!(offline.engine.state.count_dirty().unwrap(), 0);
    }

    #[test]
    fn a_file_is_only_what_was_read_if_it_looks_the_same_afterwards() {
        let scratch = Scratch::new("read");
        let path = scratch.path().join("data.db");
        fs::write(&path, "0123456789").unwrap();
        let Looked::Found(before) = look(&path, "data.db") else {
            panic!("a file");
        };
        assert!(still_as_read(&path, &before));

        // Written to while it was read: longer, or the same size at a
        // later time.
        fs::write(&path, "0123456789+").unwrap();
        assert!(!still_as_read(&path, &before));
        fs::write(&path, "9876543210").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(!still_as_read(&path, &before));
        // Replaced by a link, or gone.
        fs::remove_file(&path).unwrap();
        assert!(!still_as_read(&path, &before));
        symlink("elsewhere", &path).unwrap();
        assert!(!still_as_read(&path, &before));
    }

    #[test]
    fn a_file_that_keeps_changing_is_tried_again_and_then_reported_as_not_current() {
        let mut offline = Offline::new("changing");
        let root = offline.root("data");
        let path = Path::new(&root.path).join("busy.db");
        fs::write(&path, "x").unwrap();
        offline
            .engine
            .state
            .mark_dirty(root.root_id, "busy.db", 100, 0, 0)
            .unwrap();
        let waiting = |offline: &Offline, now| offline.engine.state.due(now, 10).unwrap();

        // Twice it is read again after a pause that grows.
        let dirty = waiting(&offline, 100).remove(0);
        offline
            .engine
            .changed_while_read(dirty, &path, 100)
            .unwrap();
        assert_eq!(waiting(&offline, 104), []);
        let dirty = waiting(&offline, 105).remove(0);
        offline
            .engine
            .changed_while_read(dirty, &path, 105)
            .unwrap();
        assert_eq!(waiting(&offline, 134), []);
        assert_eq!(offline.engine.state.issues().unwrap(), []);

        // The third time it is reported and left alone for a while. It
        // stays in the queue: nothing claims that it is backed up.
        let dirty = waiting(&offline, 135).remove(0);
        offline
            .engine
            .changed_while_read(dirty, &path, 135)
            .unwrap();
        let issues = offline.engine.state.issues().unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, issue::FILE_CHANGING);
        assert_eq!(issues[0].subject, path.display().to_string());
        assert!(issues[0].detail.contains("an older one"));
        assert_eq!(waiting(&offline, 734), []);
        assert_eq!(waiting(&offline, 735).len(), 1);

        // Once it holds still it is captured like any other file, and
        // what was said about it is no longer so.
        assert_eq!(offline.work(735).versions_captured, 1);
        assert_eq!(offline.engine.state.count_dirty().unwrap(), 0);
        assert_eq!(offline.engine.state.issues().unwrap(), []);
    }

    /// A commit can reach the server without its answer reaching the
    /// agent. The next try has to be a version of the same file: under a
    /// second ID, a later deletion would end one of the two and a restore
    /// would bring the deleted file back.
    #[test]
    fn a_new_file_keeps_the_id_of_its_first_try() {
        let mut offline = Offline::new("first-try");
        let root = offline.root("docs");
        let path = Path::new(&root.path).join("new.txt");
        fs::write(&path, "new").unwrap();
        offline
            .engine
            .state
            .mark_dirty(root.root_id, "new.txt", 10, 0, 0)
            .unwrap();
        let mut tries = Vec::new();
        for now in [10, 20] {
            let mut dirty = offline.engine.state.due(now, 10).unwrap().remove(0);
            match offline
                .engine
                .examine(&path, &mut dirty, None, now)
                .unwrap()
            {
                Examined::Changed(_, file_id) => tries.push(file_id),
                _ => panic!("a new file needs a version"),
            }
            // The upload happens here, and nothing comes back.
            offline.engine.state.put_back(&dirty, now + 10).unwrap();
        }
        assert_eq!(tries[0], tries[1]);

        // Once it is recorded the queue forgets the ID with the path.
        assert_eq!(offline.work(30).versions_captured, 1);
        let recorded = offline.engine.state.file(root.root_id, "new.txt").unwrap();
        assert_eq!(recorded.unwrap().file_id, tries[0]);
        fs::remove_file(&path).unwrap();
        offline
            .engine
            .state
            .mark_dirty(root.root_id, "new.txt", 40, 0, 0)
            .unwrap();
        assert_eq!(offline.engine.state.due(40, 10).unwrap()[0].file_id, None);
    }

    #[test]
    fn a_file_saved_again_with_the_same_content_makes_no_version_and_is_not_read_twice() {
        let mut offline = Offline::new("resave");
        let root = offline.root("docs");
        let path = Path::new(&root.path).join("same.txt");
        fs::write(&path, "the same").unwrap();
        offline.engine.rescan(&root, 1).unwrap();
        assert_eq!(offline.work(1).versions_captured, 1);

        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(9);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        offline.engine.rescan(&root, 2).unwrap();
        assert_eq!(offline.engine.state.count_dirty().unwrap(), 1);
        assert_eq!(offline.work(2).versions_captured, 0);
        // The new time is remembered: the next rescan has no question.
        offline.engine.rescan(&root, 3).unwrap();
        assert_eq!(offline.engine.state.count_dirty().unwrap(), 0);
        assert_eq!(offline.engine.state.count_spool().unwrap(), 1);
    }
}
