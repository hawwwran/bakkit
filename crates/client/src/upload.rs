// SPDX-License-Identifier: AGPL-3.0-or-later
//! One upload: sealed objects go to the server in planned batches, and a
//! signed commit turns them into versions (ADR 0009, sections 3 and 6).
//!
//! The server answers a plan with what it already has, so only new objects
//! travel. Objects wait in memory until a batch is full; the batch size
//! bounds that memory whatever the size of the file being backed up.

use std::fmt;

use bakkit_core::{
    ManifestId, ObjectId, ObjectSink, OsRandom, RandomSource, ReferenceDigest, RepositoryId,
    SealedObject,
};
use bakkit_protocol::{
    Commit, CommitRequest, CommitVersion, CommittedVersion, Hex, MAX_OBJECTS_PER_PLAN,
    MAX_REFERENCES_PER_PLAN, MAX_VERSIONS_PER_COMMIT, PlanObject, PlanRequest, PlanState,
    VersionEntry,
};

use crate::connection::Connection;
use crate::http::FetchError;

/// Ciphertext held back for one plan request. With the object that crosses
/// the line this is at most about 12 MiB.
const BATCH_BYTES: usize = 8 * 1024 * 1024;
/// The server takes 100000 objects per upload. A file of more chunks
/// continues under a new upload ID: stored objects belong to the
/// repository, not to the upload that brought them.
const OBJECTS_PER_UPLOAD_ID: usize = 90_000;

/// What an upload sent and what the server had already.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UploadStats {
    pub objects_sent: u64,
    pub bytes_sent: u64,
    pub objects_already_stored: u64,
    pub bytes_already_stored: u64,
}

#[derive(Debug)]
pub enum UploadError {
    Server(FetchError),
    /// The server's answer does not fit the request it answers.
    UnexpectedAnswer,
    /// More versions than one commit takes; the caller commits in batches.
    TooManyVersions,
}

/// Which repository a commit is for; part of what the device signs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepositoryIdentity {
    pub repository_id: RepositoryId,
    pub epoch: u64,
}

pub struct Upload {
    identity: RepositoryIdentity,
    upload_id: [u8; 16],
    planned_under_this_id: usize,
    objects_per_upload_id: usize,
    /// Upload IDs this upload outgrew. They stay open until the commit: an
    /// open upload keeps the orphan collector away from what it planned,
    /// and nothing refers to these objects before the commit does.
    outgrown_upload_ids: Vec<[u8; 16]>,
    batch: Vec<SealedObject>,
    batch_bytes: usize,
    batch_references: usize,
    /// What a commit has to name for each manifest stored through this upload.
    manifests: Vec<(ManifestId, ReferenceDigest)>,
    stats: UploadStats,
}

/// The upload as the place sealed objects go to, over one connection.
pub struct UploadSink<'u, 'c, 'a> {
    upload: &'u mut Upload,
    connection: &'c mut Connection<'a>,
}

impl Upload {
    /// Nothing is sent yet: the server learns of the upload with its first plan.
    pub fn begin(identity: RepositoryIdentity) -> Self {
        Self {
            identity,
            upload_id: new_upload_id(),
            planned_under_this_id: 0,
            objects_per_upload_id: OBJECTS_PER_UPLOAD_ID,
            outgrown_upload_ids: Vec::new(),
            batch: Vec::new(),
            batch_bytes: 0,
            batch_references: 0,
            manifests: Vec::new(),
            stats: UploadStats::default(),
        }
    }

    pub fn sink<'u, 'c, 'a>(
        &'u mut self,
        connection: &'c mut Connection<'a>,
    ) -> UploadSink<'u, 'c, 'a> {
        UploadSink {
            upload: self,
            connection,
        }
    }

    pub fn stats(&self) -> UploadStats {
        self.stats
    }

    /// The reference digest of a manifest that went through this upload.
    pub fn manifest_digest(&self, id: ManifestId) -> Option<ReferenceDigest> {
        self.manifests
            .iter()
            .find_map(|(manifest, digest)| (*manifest == id).then_some(*digest))
    }

    /// Sends what is still waiting and commits `versions`. Committing again
    /// after a lost answer returns the first answer.
    pub fn commit(
        &mut self,
        connection: &mut Connection<'_>,
        versions: &[VersionEntry],
    ) -> Result<Vec<CommittedVersion>, UploadError> {
        if versions.is_empty() || versions.len() > MAX_VERSIONS_PER_COMMIT {
            return Err(UploadError::TooManyVersions);
        }
        self.flush(connection)?;
        let message = Commit {
            server_id: connection.accounts().server_id(),
            account_id: connection.account_id(),
            repository_id: self.identity.repository_id,
            epoch: self.identity.epoch,
            key_id: connection.credential().key_id(),
            upload_id: self.upload_id,
            versions,
        }
        .message();
        let request = CommitRequest {
            versions: versions.iter().map(CommitVersion::from).collect(),
            signature: Hex(connection.credential().sign(&message)),
        };
        let answer = connection
            .commit(&self.upload_id, &request)
            .map_err(UploadError::Server)?;
        let in_order = answer.versions.len() == versions.len()
            && answer
                .versions
                .iter()
                .zip(&request.versions)
                .all(|(committed, sent)| committed.version_id == sent.version_id);
        if !in_order {
            return Err(UploadError::UnexpectedAnswer);
        }
        // The versions protect the objects now. An upload left open would
        // only wait for its expiry, so a failure here costs nothing.
        for outgrown in self.outgrown_upload_ids.drain(..) {
            let _ = abort(connection, &outgrown);
        }
        Ok(answer.versions)
    }

    /// Gives the reservations back. Objects already stored stay until the
    /// server collects them as orphans, so a later upload finds them.
    pub fn abort(self, connection: &mut Connection<'_>) -> Result<(), UploadError> {
        for outgrown in &self.outgrown_upload_ids {
            abort(connection, outgrown)?;
        }
        abort(connection, &self.upload_id)
    }

    fn put(
        &mut self,
        connection: &mut Connection<'_>,
        object: SealedObject,
    ) -> Result<(), UploadError> {
        if let ObjectId::Manifest(id) = object.id {
            self.manifests.push((id, object.reference_digest));
        }
        // An object the batch holds already (a chunk that repeats within a
        // file) would be refused as a duplicate in one plan request.
        if self.batch.iter().any(|waiting| waiting.id == object.id) {
            return Ok(());
        }
        if self.batch.len() == MAX_OBJECTS_PER_PLAN
            || self.batch_references + object.references.len() > MAX_REFERENCES_PER_PLAN
        {
            self.flush(connection)?;
        }
        self.batch_bytes += object.blob.len();
        self.batch_references += object.references.len();
        self.batch.push(object);
        if self.batch_bytes >= BATCH_BYTES {
            self.flush(connection)?;
        }
        Ok(())
    }

    fn flush(&mut self, connection: &mut Connection<'_>) -> Result<(), UploadError> {
        if self.batch.is_empty() {
            return Ok(());
        }
        if self.planned_under_this_id > 0
            && self.planned_under_this_id + self.batch.len() > self.objects_per_upload_id
        {
            self.outgrown_upload_ids.push(self.upload_id);
            self.upload_id = new_upload_id();
            self.planned_under_this_id = 0;
        }
        let request = PlanRequest {
            objects: self.batch.iter().map(PlanObject::of).collect(),
        };
        let plan = connection
            .plan(&self.upload_id, &request)
            .map_err(UploadError::Server)?;
        if plan.objects.len() != self.batch.len() {
            return Err(UploadError::UnexpectedAnswer);
        }
        self.planned_under_this_id += self.batch.len();
        // In the batch's order, which is children before parents: the
        // server publishes an object only after what it refers to.
        for (object, (planned, answer)) in self
            .batch
            .iter()
            .zip(request.objects.iter().zip(&plan.objects))
        {
            if answer.object != planned.object {
                return Err(UploadError::UnexpectedAnswer);
            }
            let bytes = object.blob.len() as u64;
            match answer.state {
                PlanState::Stored => {
                    self.stats.objects_already_stored += 1;
                    self.stats.bytes_already_stored += bytes;
                }
                PlanState::Upload => {
                    connection
                        .store_object(&self.upload_id, object)
                        .map_err(UploadError::Server)?;
                    self.stats.objects_sent += 1;
                    self.stats.bytes_sent += bytes;
                }
            }
        }
        self.batch.clear();
        self.batch_bytes = 0;
        self.batch_references = 0;
        Ok(())
    }
}

fn new_upload_id() -> [u8; 16] {
    let mut id = [0; 16];
    OsRandom.fill(&mut id);
    id
}

fn abort(connection: &mut Connection<'_>, upload_id: &[u8; 16]) -> Result<(), UploadError> {
    match connection.abort(upload_id) {
        // Nothing was planned, so the server never heard of this upload.
        Err(error) if error.is_refusal("UPLOAD_NOT_FOUND") => Ok(()),
        outcome => outcome.map_err(UploadError::Server),
    }
}

impl ObjectSink for UploadSink<'_, '_, '_> {
    type Error = UploadError;

    fn put(&mut self, object: SealedObject) -> Result<(), UploadError> {
        self.upload.put(self.connection, object)
    }
}

impl fmt::Display for UploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(error) => write!(f, "{error}"),
            Self::UnexpectedAnswer => {
                f.write_str("the server's answer does not match the upload it answers")
            }
            Self::TooManyVersions => f.write_str("a commit takes between 1 and 256 versions"),
        }
    }
}

impl std::error::Error for UploadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Server(error) => Some(error),
            Self::UnexpectedAnswer | Self::TooManyVersions => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use bakkit_core::{
        AccountId, FileEntry, FileId, Repository, RepositorySecrets, RootId, back_up_file,
    };
    use bakkit_protocol::{Credential, Role, Scope, ServerId};

    use super::*;
    use crate::AccountClient;
    use crate::test_server::serve;

    /// A server that has every object already, and keeps the request lines.
    fn server_with_everything() -> (AccountClient, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&lines);
        let server = serve(move |request| {
            let line = request.lines().next().unwrap_or_default().to_owned();
            let body = request.split_once("\r\n\r\n").map_or("", |(_, body)| body);
            let answer = if line.contains("/challenges ") {
                format!(
                    r#"{{"challenge_id":"{}","nonce":"{}","expires_at":4102444800,"repository_id":"{}","epoch":1,"generation":1}}"#,
                    "c1".repeat(16),
                    "d2".repeat(32),
                    "e3".repeat(16),
                )
            } else if line.contains("/sessions ") {
                format!(
                    r#"{{"token":"{}","scope":"backup","expires_at":4102444800}}"#,
                    "5a".repeat(32)
                )
            } else if line.contains("/plan ") {
                let plan: serde_json::Value = serde_json::from_str(body).unwrap();
                let answers: Vec<_> = plan["objects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|object| {
                        serde_json::json!({"type": object["type"], "id": object["id"], "state": "stored"})
                    })
                    .collect();
                serde_json::json!({ "objects": answers }).to_string()
            } else if line.contains("/commit ") {
                let commit: serde_json::Value = serde_json::from_str(body).unwrap();
                let versions: Vec<_> = commit["versions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(1..)
                    .map(|(version, commit_seq)| {
                        serde_json::json!({"version_id": version["version_id"], "commit_seq": commit_seq})
                    })
                    .collect();
                serde_json::json!({ "versions": versions }).to_string()
            } else {
                r#"{"state":"aborted"}"#.to_owned()
            };
            seen.lock().unwrap().push(line);
            (200, answer)
        });
        (
            AccountClient::new(server, ServerId::from_bytes([1; 16])),
            lines,
        )
    }

    /// The upload ID in a request line such as `POST /api/v1/accounts/../uploads/<id>/plan`.
    fn upload_id_of(line: &str) -> &str {
        line.split("/uploads/")
            .nth(1)
            .unwrap()
            .split('/')
            .next()
            .unwrap()
    }

    /// A file of more objects than one upload takes goes on under a second
    /// upload ID. The first stays open, because it is what keeps the orphan
    /// collector from its objects, and is closed once the commit protects them.
    #[test]
    fn an_upload_that_outgrows_its_id_continues_under_another_and_keeps_the_first_open() {
        let (client, lines) = server_with_everything();
        let account_id = AccountId::from_bytes([7; 16]);
        let repository_id = RepositoryId::from_bytes([0xe3; 16]);
        let secrets = RepositorySecrets::generate(&mut OsRandom);
        let repository = Repository::new(account_id, repository_id, &secrets);
        let device = Credential::from_seed(Role::Device, &[3; 32]);
        let mut connection = Connection::open(&client, account_id, &device, Scope::Backup).unwrap();

        let mut upload = Upload::begin(RepositoryIdentity {
            repository_id,
            epoch: 1,
        });
        upload.objects_per_upload_id = 4;
        let mut versions = Vec::new();
        for number in 0..4u8 {
            let entry = FileEntry {
                root_id: RootId::from_bytes([1; 16]),
                file_id: FileId::from_bytes([number; 16]),
                relative_path: format!("file-{number}"),
                mode: 0o644,
                mtime_ns: 0,
            };
            let (manifest_id, _) = back_up_file(
                &repository,
                entry,
                &[number; 100][..],
                &mut OsRandom,
                &mut upload.sink(&mut connection),
            )
            .unwrap();
            // Two objects per file; planned after every file, as a full batch would be.
            upload.flush(&mut connection).unwrap();
            versions.push(VersionEntry::Content {
                file_id: FileId::from_bytes([number; 16]),
                root_id: RootId::from_bytes([1; 16]),
                manifest_id,
                reference_digest: upload.manifest_digest(manifest_id).unwrap(),
            });
        }
        let committed = upload.commit(&mut connection, &versions).unwrap();
        assert_eq!(committed.len(), 4);
        assert_eq!(upload.stats().objects_already_stored, 8);

        let lines = lines.lock().unwrap();
        let routes: Vec<(&str, &str)> = lines
            .iter()
            .filter(|line| line.contains("/uploads/"))
            .map(|line| {
                let route = line.rsplit('/').nth(1).unwrap().split(' ').next().unwrap();
                (upload_id_of(line), route)
            })
            .collect();
        let (first, second) = (routes[0].0, routes[2].0);
        assert_ne!(first, second);
        assert_eq!(
            routes,
            [
                // Two objects per file: two files fill the first ID.
                (first, "plan"),
                (first, "plan"),
                (second, "plan"),
                (second, "plan"),
                (second, "commit"),
                (first, "abort"),
            ]
        );
    }
}
