// SPDX-License-Identifier: AGPL-3.0-or-later
//! The catalog of a repository as a key holder sees it: every committed
//! version with its decrypted manifest.
//!
//! The server lists versions by opaque IDs (ADR 0009, section 1). Names and
//! paths are inside the manifests, so the catalog is built on the client,
//! from nothing but the server's answers and the repository's keys. No
//! local database is involved: this is what a restore on an empty machine
//! starts from.

use std::collections::BTreeMap;
use std::fmt;

use bakkit_core::{
    FileId, FileManifest, ManifestId, ObjectId, ObjectSource, ReferenceDigest, Repository,
    RestoreError, RootId, read_manifest,
};
use bakkit_protocol::{Hex, RemovalReason, VersionKind, VersionRecord, VersionState};

use crate::connection::Connection;
use crate::http::FetchError;

impl ObjectSource for Connection<'_> {
    type Error = FetchError;

    fn get(&mut self, id: ObjectId) -> Result<Vec<u8>, FetchError> {
        self.object(id)
    }
}

/// One committed version of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogVersion {
    /// Orders all versions of the repository; assigned by the server.
    pub commit_seq: u64,
    /// What the owner's operations on a version name it by.
    pub version_id: Hex<16>,
    /// Server time of receipt as the server wrote it.
    pub received_at: String,
    pub root_id: RootId,
    pub file_id: FileId,
    pub change: Change,
    /// Normal history, waiting to be removed, or held by the owner.
    pub state: VersionState,
    /// Why a pending version is pending.
    pub reason: Option<RemovalReason>,
    /// When a pending version may be removed, Unix seconds of the server's clock.
    pub eligible_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Content {
        manifest_id: ManifestId,
        manifest: Box<FileManifest>,
        /// The server's record of the digest the committing device signed
        /// for this manifest; a restore compares it with the digest of what
        /// it decrypted.
        reference_digest: ReferenceDigest,
    },
    /// The device stated that the source file was deleted.
    Deleted,
    /// The version is on record and its manifest cannot be read: the server
    /// lost it, or what it serves is not what a key holder stored. Nothing
    /// is known about the version but what the server's record says.
    Unreadable,
}

#[derive(Debug)]
pub enum CatalogError {
    Server(FetchError),
    Manifest {
        commit_seq: u64,
        error: RestoreError<FetchError>,
    },
    /// The server's record of a version says something else than the
    /// manifest it names, which only a key holder can have written.
    RecordMismatch {
        commit_seq: u64,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// In commit order.
    versions: Vec<CatalogVersion>,
}

impl Catalog {
    /// Reads every version and its manifest. One request per version: fine
    /// for a restore and for the command line; the background agent keeps
    /// what it has seen. A manifest that is lost or damaged makes its
    /// version [`Change::Unreadable`] and does not stand in the way of the
    /// others; a server that cannot be asked is an error.
    pub fn load(
        connection: &mut Connection<'_>,
        repository: &Repository,
    ) -> Result<Self, CatalogError> {
        let records = connection.all_versions().map_err(CatalogError::Server)?;
        let mut versions = Vec::with_capacity(records.len());
        for record in records {
            versions.push(open_record(connection, repository, &record)?);
        }
        Ok(Self { versions })
    }

    #[cfg(test)]
    pub(crate) fn of_versions(versions: Vec<CatalogVersion>) -> Self {
        Self { versions }
    }

    pub fn versions(&self) -> &[CatalogVersion] {
        &self.versions
    }

    pub fn last_commit_seq(&self) -> Option<u64> {
        self.versions.last().map(|version| version.commit_seq)
    }

    /// The files that existed after the commit numbered `as_of`, or now:
    /// for every file its latest version up to there, unless that is a
    /// deletion. Ordered by root and path. A file whose latest version is
    /// unreadable is not among them; [`Self::unreadable_at`] names it.
    ///
    /// A path holds one file. Two file IDs can come to name the same path
    /// (a file stored anew while the manifest of its old ID could not be
    /// read): the one committed last is the file, and the others are
    /// listed with it as shadowed.
    pub fn files_at(&self, as_of: Option<u64>) -> Vec<FileAt<'_>> {
        let mut by_path: BTreeMap<(RootId, &str), FileAt<'_>> = BTreeMap::new();
        for version in self.latest_at(as_of) {
            let Change::Content {
                manifest_id,
                manifest,
                reference_digest,
            } = &version.change
            else {
                continue;
            };
            let mut file = FileAt {
                version,
                manifest_id: *manifest_id,
                manifest: manifest.as_ref(),
                reference_digest: *reference_digest,
                shadowed: Vec::new(),
            };
            let path = (version.root_id, manifest.relative_path.as_str());
            if let Some(mut other) = by_path.remove(&path) {
                if other.version.commit_seq > file.version.commit_seq {
                    std::mem::swap(&mut other, &mut file);
                }
                file.shadowed.push(other.version.file_id);
                file.shadowed.append(&mut other.shadowed);
            }
            by_path.insert(path, file);
        }
        by_path.into_values().collect()
    }

    /// The files whose state at `as_of` is a version that cannot be read: a
    /// restore of that point is missing them.
    pub fn unreadable_at(&self, as_of: Option<u64>) -> Vec<&CatalogVersion> {
        self.latest_at(as_of)
            .filter(|version| version.change == Change::Unreadable)
            .collect()
    }

    fn latest_at(&self, as_of: Option<u64>) -> impl Iterator<Item = &CatalogVersion> {
        let mut latest: BTreeMap<(RootId, FileId), &CatalogVersion> = BTreeMap::new();
        for version in &self.versions {
            if as_of.is_none_or(|limit| version.commit_seq <= limit) {
                latest.insert((version.root_id, version.file_id), version);
            }
        }
        latest.into_values()
    }
}

/// A file as it was at one point of the history.
#[derive(Debug, Clone)]
pub struct FileAt<'a> {
    pub version: &'a CatalogVersion,
    pub manifest_id: ManifestId,
    pub manifest: &'a FileManifest,
    pub reference_digest: ReferenceDigest,
    /// Other file IDs whose latest version names this path and is older.
    pub shadowed: Vec<FileId>,
}

fn open_record(
    connection: &mut Connection<'_>,
    repository: &Repository,
    record: &VersionRecord,
) -> Result<CatalogVersion, CatalogError> {
    let commit_seq = record.commit_seq;
    let change = match (record.kind, record.content()) {
        (VersionKind::Tombstone, _) => Change::Deleted,
        (VersionKind::Content, None) => return Err(CatalogError::RecordMismatch { commit_seq }),
        (VersionKind::Content, Some((manifest_id, reference_digest))) => {
            match read_manifest(repository, connection, manifest_id) {
                Ok(manifest) => {
                    // The manifest is authenticated under the repository's
                    // keys and the record is the server's word: they have
                    // to agree.
                    if manifest.root_id != record.root_id() || manifest.file_id != record.file_id()
                    {
                        return Err(CatalogError::RecordMismatch { commit_seq });
                    }
                    Change::Content {
                        manifest_id,
                        manifest: Box::new(manifest),
                        reference_digest,
                    }
                }
                Err(error) if is_lost_or_damaged(&error) => Change::Unreadable,
                Err(error) => return Err(CatalogError::Manifest { commit_seq, error }),
            }
        }
    };
    Ok(CatalogVersion {
        commit_seq,
        version_id: record.version_id,
        received_at: record.received_at.clone(),
        root_id: record.root_id(),
        file_id: record.file_id(),
        change,
        state: record.state,
        reason: record.reason,
        eligible_at: record.eligible_at,
    })
}

/// Whether asking again would change nothing: the server says the object is
/// gone, or it served something a key holder did not write.
pub(crate) fn is_lost_or_damaged(error: &RestoreError<FetchError>) -> bool {
    match error {
        RestoreError::Fetch { error, .. } => {
            error.is_refusal("OBJECT_LOST") || error.is_refusal("OBJECT_NOT_FOUND")
        }
        RestoreError::Object { .. }
        | RestoreError::Malformed { .. }
        | RestoreError::Inconsistent(_) => true,
        RestoreError::Write(_) => false,
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(error) => write!(f, "{error}"),
            Self::Manifest { commit_seq, error } => {
                write!(f, "version {commit_seq} cannot be read: {error}")
            }
            Self::RecordMismatch { commit_seq } => write!(
                f,
                "the server's record of version {commit_seq} does not match the version's own data"
            ),
        }
    }
}

impl std::error::Error for CatalogError {}

#[cfg(test)]
mod tests {
    use bakkit_core::{AccountId, OsRandom, RepositoryId, RepositorySecrets};
    use bakkit_protocol::{Credential, Role, Scope, ServerId};

    use super::*;
    use crate::AccountClient;
    use crate::test_server::serve;

    /// A repository of three versions: a file whose manifest answers with
    /// `manifest_answer`, the same file deleted, and another file whose
    /// manifest the server lost.
    fn load_with(manifest_answer: (u16, &'static str)) -> Result<Catalog, CatalogError> {
        let record = |commit_seq: u64, file: &str, kind: &str, manifest: &str| {
            let (manifest_id, digest) = if kind == "content" {
                (
                    format!("\"{manifest}\""),
                    format!("\"{}\"", "dd".repeat(32)),
                )
            } else {
                ("null".to_owned(), "null".to_owned())
            };
            format!(
                r#"{{"commit_seq":{commit_seq},"version_id":"{}","file_id":"{}","root_id":"{}","kind":"{kind}","manifest_id":{manifest_id},"reference_digest":{digest},"key_id":"{}","received_at":"2026-12-03 10:00:00.000000","state":"retained","reason":null,"eligible_at":null,"deletion_generation":0}}"#,
                format!("{commit_seq:02x}").repeat(16),
                file.repeat(16),
                "01".repeat(16),
                "0b".repeat(16),
            )
        };
        let page = format!(
            r#"{{"versions":[{},{},{}],"more":false}}"#,
            record(1, "f1", "content", &"a1".repeat(16)),
            record(2, "f1", "tombstone", ""),
            record(3, "f2", "content", &"a2".repeat(16)),
        );
        let server = serve(move |request| {
            let line = request.lines().next().unwrap_or_default();
            if line.contains("/challenges ") {
                let body = format!(
                    r#"{{"challenge_id":"{}","nonce":"{}","expires_at":4102444800,"repository_id":"{}","epoch":1,"generation":1}}"#,
                    "c1".repeat(16),
                    "d2".repeat(32),
                    "e3".repeat(16),
                );
                (200, body)
            } else if line.contains("/sessions ") {
                let body = format!(
                    r#"{{"token":"{}","scope":"read","expires_at":4102444800}}"#,
                    "5a".repeat(32)
                );
                (200, body)
            } else if line.contains("/versions") {
                (200, page.clone())
            } else if line.contains(&format!("/objects/2/{}", "a1".repeat(16))) {
                (manifest_answer.0, manifest_answer.1.to_owned())
            } else {
                (410, r#"{"error":{"code":"OBJECT_LOST"}}"#.to_owned())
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
        Catalog::load(&mut connection, &repository)
    }

    /// One lost or damaged manifest must not take the repository's catalog
    /// with it: backup and restore of everything else begin with this load.
    #[test]
    fn a_lost_or_damaged_manifest_makes_its_version_unreadable_and_nothing_else() {
        for answer in [
            (410, r#"{"error":{"code":"OBJECT_LOST"}}"#),
            (404, r#"{"error":{"code":"OBJECT_NOT_FOUND"}}"#),
            (200, "not an object a key holder sealed"),
        ] {
            let catalog = load_with(answer).unwrap();
            let changes: Vec<&Change> = catalog
                .versions()
                .iter()
                .map(|version| &version.change)
                .collect();
            assert_eq!(
                changes,
                [&Change::Unreadable, &Change::Deleted, &Change::Unreadable]
            );
            assert!(catalog.files_at(None).is_empty());

            // Now: the first file is deleted, the second cannot be read.
            let unreadable: Vec<u64> = catalog
                .unreadable_at(None)
                .iter()
                .map(|version| version.commit_seq)
                .collect();
            assert_eq!(unreadable, [3]);
            // After the first commit the first file was there, unreadable.
            assert_eq!(catalog.unreadable_at(Some(1))[0].commit_seq, 1);
        }
    }

    fn content(commit_seq: u64, file: u8, path: &str) -> CatalogVersion {
        let (root_id, file_id) = (RootId::from_bytes([1; 16]), FileId::from_bytes([file; 16]));
        CatalogVersion {
            commit_seq,
            version_id: Hex([commit_seq as u8; 16]),
            received_at: String::new(),
            state: VersionState::Retained,
            reason: None,
            eligible_at: None,
            root_id,
            file_id,
            change: Change::Content {
                manifest_id: ManifestId::from_bytes([commit_seq as u8; 16]),
                manifest: Box::new(FileManifest {
                    root_id,
                    file_id,
                    kind: bakkit_core::FileKind::File,
                    relative_path: path.to_owned(),
                    mode: 0o644,
                    mtime_ns: 0,
                    size: 0,
                    content_sha256: [0; 32],
                    layout: bakkit_core::ChunkLayout::Inline(Vec::new()),
                }),
                reference_digest: [0; 32],
            },
        }
    }

    /// Restore writes one file per path, and a backup has to know every
    /// file ID a path has, or deleting the path would bring an old one back.
    #[test]
    fn a_path_named_by_several_file_ids_is_the_file_committed_last() {
        let catalog = Catalog {
            versions: vec![
                content(1, 0xa, "notes.txt"),
                content(2, 0xc, "notes.txt"),
                content(3, 0xb, "notes.txt"),
                content(4, 0xd, "other.txt"),
                content(5, 0xa, "notes.txt"),
            ],
        };
        let files = catalog.files_at(None);
        let seen: Vec<(&str, u64)> = files
            .iter()
            .map(|file| {
                (
                    file.manifest.relative_path.as_str(),
                    file.version.commit_seq,
                )
            })
            .collect();
        assert_eq!(seen, [("notes.txt", 5), ("other.txt", 4)]);
        let mut shadowed = files[0].shadowed.clone();
        shadowed.sort();
        assert_eq!(
            shadowed,
            [FileId::from_bytes([0xb; 16]), FileId::from_bytes([0xc; 16])]
        );
        assert!(files[1].shadowed.is_empty());

        // Earlier, the file committed last was another one.
        let then = catalog.files_at(Some(3));
        assert_eq!(then.len(), 1);
        assert_eq!(then[0].version.file_id, FileId::from_bytes([0xb; 16]));
        assert_eq!(then[0].shadowed.len(), 2);
    }

    #[test]
    fn a_server_that_cannot_be_asked_is_an_error_and_not_a_lost_manifest() {
        for answer in [
            (500, r#"{"error":{"code":"INTERNAL_ERROR"}}"#),
            (403, r#"{"error":{"code":"SCOPE_NOT_SUFFICIENT"}}"#),
        ] {
            let outcome = load_with(answer);
            assert!(
                matches!(outcome, Err(CatalogError::Manifest { commit_seq: 1, .. })),
                "{outcome:?}"
            );
        }
    }
}
