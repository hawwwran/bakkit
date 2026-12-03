// SPDX-License-Identifier: AGPL-3.0-or-later
//! Backing up one directory as one root: new and changed files become
//! versions, files that are gone become tombstones.
//!
//! What the root looked like at the last backup comes from the catalog on
//! the server, so no local state is needed. The background agent (M5) keeps
//! such state to avoid reading the catalog on every run; the rules for what
//! counts as changed or deleted are the ones here.
//!
//! A file whose size and mode are as they were and whose time is not is
//! read and compared with the hash in its manifest. Saved again with the
//! same content, it makes no new version: the time alone is not a change,
//! and a restore gives the file the time of the version it restores. The
//! price is that such a file is read on every run until its content
//! changes; the background agent's local state will remember it instead.
//!
//! A deletion is committed only when the whole directory tree could be
//! listed. A subdirectory that cannot be read hides its files without
//! saying anything about them, and a tombstone is a statement.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use bakkit_core::{
    BackupError, FileEntry, FileId, FileKind, FileManifest, OsRandom, RandomSource, Repository,
    RootId, back_up_file, back_up_symlink, content_sha256, validate_relative_path,
};
use bakkit_protocol::{MAX_VERSIONS_PER_COMMIT, VersionEntry, VersionState};

use crate::catalog::{Catalog, CatalogError};
use crate::connection::Connection;
use crate::upload::{RepositoryIdentity, Upload, UploadError, UploadStats};

#[derive(Debug, Default)]
pub struct BackupReport {
    pub files_backed_up: u64,
    pub files_unchanged: u64,
    pub files_deleted: u64,
    /// Files of the last backup for which no deletion was recorded because
    /// the root listed as empty ([`EmptyRoot::KeepFiles`]).
    pub deletions_withheld: u64,
    /// Bytes of file content read for the new versions.
    pub bytes_read: u64,
    /// Entries that were not backed up, each with the reason.
    pub skipped: Vec<Skipped>,
    pub upload: UploadStats,
    /// The number of the last commit this backup made, if it made any.
    pub last_commit_seq: Option<u64>,
}

/// What a root that lists as empty means when the last backup had files.
/// A drive that is not mounted shows the place of its files as an empty
/// directory, and "all of it was deleted" is the wrong thing to record then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyRoot {
    /// Record nothing and say so in the report.
    KeepFiles,
    /// The caller knows the files were deleted.
    RecordDeletions,
}

#[derive(Debug)]
pub struct Skipped {
    pub path: PathBuf,
    pub reason: SkipReason,
}

#[derive(Debug)]
pub enum SkipReason {
    /// Format v1 stores paths as UTF-8.
    NameNotUtf8,
    PathTooLong,
    /// A socket, a pipe or a device: nothing to back up.
    SpecialFile,
    Unreadable(io::Error),
}

#[derive(Debug)]
pub enum BackupTreeError {
    Catalog(CatalogError),
    /// The root itself cannot be listed. Nothing was committed.
    Root {
        path: PathBuf,
        error: io::Error,
    },
    File {
        path: PathBuf,
        error: BackupError<UploadError>,
    },
    Upload(UploadError),
}

/// Backs up `directory` as the root `root_id`. Commits in batches, so an
/// error leaves the versions of earlier batches committed and nothing of
/// the batch it interrupted.
pub fn back_up_directory(
    connection: &mut Connection<'_>,
    repository: &Repository,
    identity: RepositoryIdentity,
    root_id: RootId,
    directory: &Path,
    empty_root: EmptyRoot,
) -> Result<BackupReport, BackupTreeError> {
    let catalog = Catalog::load(connection, repository).map_err(BackupTreeError::Catalog)?;
    let known: BTreeMap<&str, Known<'_>> = catalog
        .files_at(None)
        .into_iter()
        .filter(|file| file.version.root_id == root_id)
        .map(|file| {
            let known = Known {
                file_id: file.version.file_id,
                manifest: file.manifest,
                leaving: file.version.state == VersionState::Pending,
                shadowed: file.shadowed,
            };
            (file.manifest.relative_path.as_str(), known)
        })
        .collect();

    let mut report = BackupReport::default();
    let mut listing = Listing::default();
    list(directory, "", &mut listing).map_err(|error| BackupTreeError::Root {
        path: directory.to_path_buf(),
        error,
    })?;
    report.skipped = std::mem::take(&mut listing.skipped);

    let mut batch = Batch::begin(identity);
    let found = RootState {
        root_id,
        known: &known,
        listing: &listing,
        empty_root,
    };
    let outcome = fill_and_commit(connection, repository, found, &mut batch, &mut report);
    if outcome.is_err() {
        // Reservations of a batch that will not be committed go back now
        // instead of in a day. The error that stopped the backup is the
        // one to report, whatever this answers.
        let _ = batch.upload.abort(connection);
    }
    outcome.map(|()| report)
}

/// The root as the catalog has it and as the walk found it.
#[derive(Clone, Copy)]
struct RootState<'a> {
    root_id: RootId,
    known: &'a BTreeMap<&'a str, Known<'a>>,
    listing: &'a Listing,
    empty_root: EmptyRoot,
}

fn fill_and_commit(
    connection: &mut Connection<'_>,
    repository: &Repository,
    root: RootState<'_>,
    batch: &mut Batch,
    report: &mut BackupReport,
) -> Result<(), BackupTreeError> {
    let RootState {
        root_id,
        known,
        listing,
        empty_root,
    } = root;
    // File IDs an earlier run left beside the one a path has now end here,
    // whatever the walk found: a later deletion of the path would otherwise
    // bring their old content back.
    for file_id in known.values().flat_map(|known| &known.shadowed) {
        batch.versions.push(VersionEntry::Tombstone {
            version_id: random_id(),
            file_id: *file_id,
            root_id,
        });
        batch.commit_when_full(connection, report)?;
    }

    for found in &listing.entries {
        let before = known.get(found.relative_path.as_str());
        if before.is_some_and(|known| known.is_unchanged(found)) {
            report.files_unchanged += 1;
            continue;
        }
        let entry = FileEntry {
            root_id,
            file_id: before.map_or_else(new_file_id, |known| known.file_id),
            relative_path: found.relative_path.clone(),
            mode: found.mode,
            mtime_ns: found.mtime_ns,
        };
        match batch.back_up(connection, repository, entry, found) {
            Ok(bytes) => {
                report.files_backed_up += 1;
                report.bytes_read += bytes;
            }
            // One file that cannot be read does not stop the others.
            Err(BackupError::Read(error)) => report.skipped.push(Skipped {
                path: found.path.clone(),
                reason: SkipReason::Unreadable(error),
            }),
            Err(error) => {
                return Err(BackupTreeError::File {
                    path: found.path.clone(),
                    error,
                });
            }
        }
        batch.commit_when_full(connection, report)?;
    }

    let looks_unmounted = listing.entries.is_empty() && empty_root == EmptyRoot::KeepFiles;
    if listing.complete && looks_unmounted {
        report.deletions_withheld = known.len() as u64;
    } else if listing.complete {
        let seen: BTreeSet<&str> = listing
            .entries
            .iter()
            .map(|found| found.relative_path.as_str())
            .collect();
        for (path, gone) in known {
            if seen.contains(path) {
                continue;
            }
            batch.versions.push(VersionEntry::Tombstone {
                version_id: random_id(),
                file_id: gone.file_id,
                root_id,
            });
            report.files_deleted += 1;
            batch.commit_when_full(connection, report)?;
        }
    }
    batch.commit(connection, report)
}

/// The latest version of a path, as far as the next backup needs it.
struct Known<'a> {
    file_id: FileId,
    manifest: &'a FileManifest,
    /// The owner asked for this version's removal: it will be gone, so it
    /// is no backup of the file as it is now.
    leaving: bool,
    shadowed: Vec<FileId>,
}

impl Known<'_> {
    /// Whether the catalog already has the entry as it is now. Same kind,
    /// size, mode and time: the content is not read, and a file changed
    /// without any of these changing is missed, as by every tool that does
    /// not read everything every time. With another time the content
    /// decides. A file that cannot be read counts as changed, so that the
    /// backup of it fails where failures are reported.
    fn is_unchanged(&self, found: &Found) -> bool {
        if self.leaving || self.manifest.mode != found.mode {
            return false;
        }
        match (&self.manifest.kind, &found.kind) {
            (FileKind::Symlink { target }, FoundKind::Symlink { target: now }) => target == now,
            (FileKind::File, FoundKind::File { size }) if self.manifest.size == *size => {
                self.manifest.mtime_ns == found.mtime_ns
                    || File::open(&found.path)
                        .and_then(content_sha256)
                        .is_ok_and(|hash| hash == self.manifest.content_sha256)
            }
            _ => false,
        }
    }
}

struct Found {
    path: PathBuf,
    relative_path: String,
    kind: FoundKind,
    mode: u32,
    mtime_ns: i64,
}

enum FoundKind {
    File { size: u64 },
    Symlink { target: Vec<u8> },
}

struct Listing {
    entries: Vec<Found>,
    skipped: Vec<Skipped>,
    /// False once a directory could not be read: what is missing from
    /// `entries` may then exist.
    complete: bool,
}

impl Default for Listing {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            skipped: Vec::new(),
            complete: true,
        }
    }
}

/// Lists `directory` in name order, depth first. An error is returned only
/// for `directory` itself; below it, what cannot be read is noted.
fn list(directory: &Path, prefix: &str, listing: &mut Listing) -> io::Result<()> {
    let mut names: Vec<_> = fs::read_dir(directory)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<_>>()?;
    names.sort();
    for name in names {
        let path = directory.join(&name);
        let mut skip = |reason| {
            listing.skipped.push(Skipped {
                path: path.clone(),
                reason,
            });
        };
        let Some(name) = name.to_str() else {
            // Whatever is below a directory with such a name is not seen.
            listing.complete = false;
            skip(SkipReason::NameNotUtf8);
            continue;
        };
        let relative_path = format!("{prefix}{name}");
        // Never follows a link: a link is backed up as a link.
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                listing.complete = false;
                skip(SkipReason::Unreadable(error));
                continue;
            }
        };
        if metadata.is_dir() {
            if let Err(error) = list(&path, &format!("{relative_path}/"), listing) {
                listing.complete = false;
                listing.skipped.push(Skipped {
                    path,
                    reason: SkipReason::Unreadable(error),
                });
            }
            continue;
        }
        let kind = if metadata.is_file() {
            FoundKind::File {
                size: metadata.len(),
            }
        } else if metadata.is_symlink() {
            match fs::read_link(&path) {
                Ok(target) => FoundKind::Symlink {
                    target: target.as_os_str().as_bytes().to_vec(),
                },
                Err(error) => {
                    // The path exists; leaving it out of a complete listing
                    // would state that it was deleted.
                    listing.complete = false;
                    skip(SkipReason::Unreadable(error));
                    continue;
                }
            }
        } else {
            skip(SkipReason::SpecialFile);
            continue;
        };
        if validate_relative_path(&relative_path).is_err() {
            skip(SkipReason::PathTooLong);
            continue;
        }
        listing.entries.push(Found {
            path,
            relative_path,
            kind,
            mode: metadata.permissions().mode() & 0o7777,
            mtime_ns: mtime_ns(&metadata),
        });
    }
    Ok(())
}

fn mtime_ns(metadata: &Metadata) -> i64 {
    let Ok(modified) = metadata.modified() else {
        return 0;
    };
    let nanoseconds = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(i128::MAX),
        Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(i128::MAX),
    };
    i64::try_from(nanoseconds).unwrap_or(if nanoseconds < 0 { i64::MIN } else { i64::MAX })
}

fn random_id() -> [u8; 16] {
    let mut id = [0; 16];
    OsRandom.fill(&mut id);
    id
}

fn new_file_id() -> FileId {
    FileId::from_bytes(random_id())
}

/// The versions of one commit and the upload that carries their objects.
struct Batch {
    identity: RepositoryIdentity,
    upload: Upload,
    versions: Vec<VersionEntry>,
}

impl Batch {
    fn begin(identity: RepositoryIdentity) -> Self {
        Self {
            identity,
            upload: Upload::begin(identity),
            versions: Vec::new(),
        }
    }

    /// Stores one entry's objects, notes its version and returns how many
    /// bytes of content were read.
    fn back_up(
        &mut self,
        connection: &mut Connection<'_>,
        repository: &Repository,
        entry: FileEntry,
        found: &Found,
    ) -> Result<u64, BackupError<UploadError>> {
        let (file_id, root_id) = (entry.file_id, entry.root_id);
        let mut sink = self.upload.sink(connection);
        let (manifest_id, manifest) = match &found.kind {
            FoundKind::File { .. } => {
                let content = File::open(&found.path).map_err(BackupError::Read)?;
                back_up_file(repository, entry, content, &mut OsRandom, &mut sink)?
            }
            FoundKind::Symlink { target } => {
                back_up_symlink(repository, entry, target, &mut OsRandom, &mut sink)?
            }
        };
        self.versions.push(VersionEntry::Content {
            file_id,
            root_id,
            manifest_id,
            reference_digest: self
                .upload
                .manifest_digest(manifest_id)
                .expect("the upload received the manifest that was just stored"),
        });
        Ok(manifest.size)
    }

    fn commit_when_full(
        &mut self,
        connection: &mut Connection<'_>,
        report: &mut BackupReport,
    ) -> Result<(), BackupTreeError> {
        if self.versions.len() == MAX_VERSIONS_PER_COMMIT {
            self.commit(connection, report)?;
        }
        Ok(())
    }

    /// Commits what the batch holds and leaves it empty, under a new upload.
    fn commit(
        &mut self,
        connection: &mut Connection<'_>,
        report: &mut BackupReport,
    ) -> Result<(), BackupTreeError> {
        if self.versions.is_empty() {
            return Ok(());
        }
        let committed = self
            .upload
            .commit(connection, &self.versions)
            .map_err(BackupTreeError::Upload)?;
        let stats = self.upload.stats();
        report.upload.objects_sent += stats.objects_sent;
        report.upload.bytes_sent += stats.bytes_sent;
        report.upload.objects_already_stored += stats.objects_already_stored;
        report.upload.bytes_already_stored += stats.bytes_already_stored;
        report.last_commit_seq = committed.last().map(|version| version.commit_seq);
        *self = Self::begin(self.identity);
        Ok(())
    }
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NameNotUtf8 => f.write_str("the name is not valid UTF-8"),
            Self::PathTooLong => f.write_str("the path is longer than 4096 bytes"),
            Self::SpecialFile => f.write_str("not a file, a directory or a symbolic link"),
            Self::Unreadable(error) => write!(f, "{error}"),
        }
    }
}

impl fmt::Display for BackupTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(error) => write!(f, "{error}"),
            Self::Root { path, error } => write!(f, "{}: {error}", path.display()),
            Self::File { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Upload(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for BackupTreeError {}
