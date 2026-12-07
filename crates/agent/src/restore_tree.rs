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

use crate::restore_to_disk::{RestoreToDiskError, restore_to_directory};
use bakkit_client::Catalog;
use bakkit_client::Connection;
use bakkit_client::FetchError;
use bakkit_client::{Kept, ReadLease};

#[derive(Debug, Default)]
pub struct RestoreReport {
    pub files_restored: u64,
    pub bytes_restored: u64,
    pub failures: Vec<RestoreFailure>,
    /// Files that existed at the restored point and whose version there
    /// cannot be read, so that not even their paths are known.
    pub unreadable: Vec<UnreadableFile>,
    /// Restored and verified, but the reference digest the server reports
    /// for the version differs from the one computed from what was
    /// decrypted, which is the digest the committing device signed (ADR
    /// 0009, section 6). The content is right; the server's record of it is
    /// not.
    pub reference_mismatches: Vec<PathBuf>,
    /// The server gave no read lease, stopped renewing it or let it lapse
    /// in between: a version whose removal came due during the restore may
    /// be among the failures.
    pub unprotected: bool,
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
///
/// `lease` is a read lease opened before `catalog` was loaded, so that what
/// was listed is what it covers; `None` when the server gave none. Without
/// one the restore still reads everything that is there. The lease is given
/// back when the restore ends, however it ends.
pub fn restore_tree(
    connection: &mut Connection<'_>,
    repository: &Repository,
    catalog: &Catalog,
    as_of: Option<u64>,
    directory: &Path,
    mut lease: Option<ReadLease>,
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
        unprotected: lease.is_none(),
        ..RestoreReport::default()
    };
    let outcome = restore_files(
        connection,
        repository,
        catalog,
        as_of,
        directory,
        &mut lease,
        &mut report,
    );
    if let Some(lease) = lease {
        lease.release(connection);
    }
    outcome.map(|()| report)
}

fn restore_files(
    connection: &mut Connection<'_>,
    repository: &Repository,
    catalog: &Catalog,
    as_of: Option<u64>,
    directory: &Path,
    lease: &mut Option<ReadLease>,
    report: &mut RestoreReport,
) -> Result<(), RestoreTreeError> {
    for file in catalog.files_at(as_of) {
        if let Some(held) = lease.as_mut() {
            match held.keep(connection) {
                Ok(Kept::Unbroken) => {}
                Ok(Kept::Replaced) => report.unprotected = true,
                Err(_) => {
                    *lease = None;
                    report.unprotected = true;
                }
            }
        }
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
    Ok(())
}

impl fmt::Display for RestoreTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.error)
    }
}

impl std::error::Error for RestoreTreeError {}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use bakkit_core::{AccountId, OsRandom, RepositoryId, RepositorySecrets};
    use bakkit_protocol::{Credential, Role, Scope, ServerId};

    use super::*;
    use crate::AccountClient;
    use bakkit_client::test_server::{Answer, account_route, serve, sign_in};

    /// Restores an empty catalog from a server that answers a request for
    /// a lease with `lease`; returns the report and the lease requests.
    fn restore_with(lease: Answer) -> (RestoreReport, Vec<String>) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let server = serve(move |request| {
            if let Some(answer) = sign_in(request) {
                return answer;
            }
            let route = account_route(request);
            seen.lock().unwrap().push(route.clone());
            if route == "leases" {
                lease.clone()
            } else {
                (200, r#"{"released":true}"#.to_owned())
            }
        });
        let client = AccountClient::new(server, ServerId::from_bytes([1; 16]));
        let account_id = AccountId::from_bytes([7; 16]);
        let secrets = RepositorySecrets::generate(&mut OsRandom);
        let repository =
            Repository::new(account_id, RepositoryId::from_bytes([0xe3; 16]), &secrets);
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection =
            Connection::open(&client, account_id, &credential, Scope::Read).unwrap();
        let lease = ReadLease::open(&mut connection).ok();
        let report = restore_tree(
            &mut connection,
            &repository,
            &Catalog::default(),
            None,
            Path::new("/nonexistent/nothing-is-restored"),
            lease,
        )
        .unwrap();
        let requests = requests.lock().unwrap().clone();
        (report, requests)
    }

    #[test]
    fn a_restore_holds_a_read_lease_and_gives_it_back() {
        let granted = format!(
            r#"{{"lease_id":"{}","expires_at":4102444800,"lifetime_seconds":3600}}"#,
            "1e".repeat(16)
        );
        let (report, requests) = restore_with((201, granted));
        assert!(!report.unprotected);
        assert_eq!(
            requests,
            [
                "leases".to_owned(),
                format!("leases/{}/release", "1e".repeat(16))
            ]
        );
    }

    /// A lease protects a restore and is not a condition for one: an account
    /// that has all its leases out can still be read.
    #[test]
    fn a_restore_without_a_lease_goes_on_and_says_so() {
        let refused = (409, r#"{"error":{"code":"TOO_MANY_LEASES"}}"#.to_owned());
        let (report, requests) = restore_with(refused);
        assert!(report.unprotected);
        assert!(report.failures.is_empty());
        assert_eq!(requests, ["leases"]);
    }
}
