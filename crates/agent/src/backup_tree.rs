// SPDX-License-Identifier: AGPL-3.0-or-later
//! Backing up one directory as one root: new and changed files become
//! versions, files that are gone become tombstones.
//!
//! What the root looked like at the last backup comes from the catalog on
//! the server, so no local state is needed. The background agent
//! ([`crate::agent`]) keeps such state to avoid reading the catalog on every
//! run; the rules for what counts as changed or deleted are the ones here.
//!
//! A file whose size and mode are as they were and whose time is not is
//! read and compared with the hash in its manifest. Saved again with the
//! same content, it makes no new version: the time alone is not a change,
//! and a restore gives the file the time of the version it restores. The
//! price is that such a file is read on every run until its content
//! changes; the background agent's local state remembers it instead.
//!
//! A deletion is committed only when the whole directory tree could be
//! listed. A subdirectory that cannot be read hides its files without
//! saying anything about them, and a tombstone is a statement.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use bakkit_core::{
    BackupError, FileEntry, FileId, FileKind, FileManifest, OsRandom, RandomSource, Repository,
    RootId, content_sha256,
};
use bakkit_protocol::{VersionEntry, VersionState};

use crate::activity::Activity;
use crate::catalog::{Catalog, CatalogError};
use crate::commit_batch::CommitBatch;
use crate::connection::Connection;
use crate::tree_listing::{Found, FoundKind, Listing, SkipReason, Skipped, list};
use crate::upload::{RepositoryIdentity, UploadError, UploadStats};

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

    let mut batch = CommitBatch::begin(identity);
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
        let _ = batch.abort(connection);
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
    batch: &mut CommitBatch,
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
        batch.push(VersionEntry::Tombstone {
            version_id: random_id(),
            file_id: *file_id,
            root_id,
        });
        report.commit_when_full(connection, batch)?;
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
        match batch.store(connection, repository, entry, found, &Activity::default()) {
            Ok((version, manifest)) => {
                batch.push(version);
                report.files_backed_up += 1;
                report.bytes_read += manifest.size;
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
        report.commit_when_full(connection, batch)?;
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
            batch.push(VersionEntry::Tombstone {
                version_id: random_id(),
                file_id: gone.file_id,
                root_id,
            });
            report.files_deleted += 1;
            report.commit_when_full(connection, batch)?;
        }
    }
    report.commit(connection, batch)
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

fn random_id() -> [u8; 16] {
    let mut id = [0; 16];
    OsRandom.fill(&mut id);
    id
}

fn new_file_id() -> FileId {
    FileId::from_bytes(random_id())
}

impl BackupReport {
    fn commit_when_full(
        &mut self,
        connection: &mut Connection<'_>,
        batch: &mut CommitBatch,
    ) -> Result<(), BackupTreeError> {
        if batch.is_full() {
            self.commit(connection, batch)?;
        }
        Ok(())
    }

    fn commit(
        &mut self,
        connection: &mut Connection<'_>,
        batch: &mut CommitBatch,
    ) -> Result<(), BackupTreeError> {
        let (committed, stats) = batch.commit(connection).map_err(BackupTreeError::Upload)?;
        self.upload.objects_sent += stats.objects_sent;
        self.upload.bytes_sent += stats.bytes_sent;
        self.upload.objects_already_stored += stats.objects_already_stored;
        self.upload.bytes_already_stored += stats.bytes_already_stored;
        if let Some(last) = committed.last() {
            self.last_commit_seq = Some(last.commit_seq);
        }
        Ok(())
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
