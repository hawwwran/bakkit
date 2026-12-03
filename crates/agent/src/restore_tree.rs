// SPDX-License-Identifier: AGPL-3.0-or-later
//! Restoring a whole repository state into an empty place: every root into
//! a directory of its own, named by the root's ID.
//!
//! One file failing does not stop the others. Each failure is reported with
//! its path, and the caller decides what an incomplete restore means.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use bakkit_core::{FileId, Repository, RootId};

use crate::catalog::Catalog;
use crate::connection::Connection;
use crate::http::FetchError;
use crate::restore_to_disk::{RestoreToDiskError, restore_to_directory};

#[derive(Debug, Default)]
pub struct RestoreReport {
    pub files_restored: u64,
    pub bytes_restored: u64,
    pub failures: Vec<RestoreFailure>,
    /// Files that existed at the restored point and whose version there
    /// cannot be read, so that not even their paths are known.
    pub unreadable: Vec<UnreadableFile>,
    /// Restored and verified, but the objects the version referred to are
    /// not the ones the committing device signed for (ADR 0009, section 6).
    /// The content is right; the server's record of it is not.
    pub reference_mismatches: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnreadableFile {
    pub commit_seq: u64,
    pub root_id: RootId,
    pub file_id: FileId,
}

#[derive(Debug)]
pub struct RestoreFailure {
    pub path: PathBuf,
    pub error: RestoreToDiskError<FetchError>,
}

#[derive(Debug)]
pub struct RestoreTreeError {
    pub path: PathBuf,
    pub error: io::Error,
}

/// Restores the files that existed after the commit `as_of`, or the current
/// ones, below `directory`. Nothing existing is replaced: a path that is
/// taken is one of the reported failures.
pub fn restore_tree(
    connection: &mut Connection<'_>,
    repository: &Repository,
    catalog: &Catalog,
    as_of: Option<u64>,
    directory: &Path,
) -> Result<RestoreReport, RestoreTreeError> {
    let mut report = RestoreReport {
        unreadable: catalog
            .unreadable_at(as_of)
            .into_iter()
            .map(|version| UnreadableFile {
                commit_seq: version.commit_seq,
                root_id: version.root_id,
                file_id: version.file_id,
            })
            .collect(),
        ..RestoreReport::default()
    };
    for file in catalog.files_at(as_of) {
        let root = directory.join(file.version.root_id.to_string());
        fs::create_dir_all(&root).map_err(|error| RestoreTreeError {
            path: root.clone(),
            error,
        })?;
        match restore_to_directory(repository, connection, file.manifest, &root) {
            Ok((path, references)) => {
                report.files_restored += 1;
                report.bytes_restored += file.manifest.size;
                if references.digest(file.manifest_id) != file.reference_digest {
                    report.reference_mismatches.push(path);
                }
            }
            Err(error) => report.failures.push(RestoreFailure {
                path: root.join(&file.manifest.relative_path),
                error,
            }),
        }
    }
    Ok(report)
}

impl fmt::Display for RestoreTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.error)
    }
}

impl std::error::Error for RestoreTreeError {}
