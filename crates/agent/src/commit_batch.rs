// SPDX-License-Identifier: AGPL-3.0-or-later
//! The versions of one commit and the upload that carries their objects.
//!
//! Storing an entry's objects and naming its version are two steps: a file
//! that changed while it was read has objects on the server and gets no
//! version. Such objects are what an aborted upload leaves, and the server
//! collects them if nothing comes to refer to them.

use std::fs::File;

use bakkit_core::{
    BackupError, FileEntry, FileManifest, ManifestId, ObjectSink, OsRandom, ReferenceDigest,
    Repository, SealedObject, back_up_file, back_up_symlink,
};
use bakkit_protocol::{CommittedVersion, MAX_VERSIONS_PER_COMMIT, VersionEntry};

use crate::activity::Activity;
use crate::connection::Connection;
use crate::tree_listing::{Found, FoundKind};
use crate::upload::{RepositoryIdentity, Upload, UploadError, UploadStats};

pub(crate) struct CommitBatch {
    identity: RepositoryIdentity,
    upload: Upload,
    versions: Vec<VersionEntry>,
    /// Whether the upload was given anything since it began.
    used: bool,
}

impl CommitBatch {
    pub(crate) fn begin(identity: RepositoryIdentity) -> Self {
        Self {
            identity,
            upload: Upload::begin(identity),
            versions: Vec::new(),
            used: false,
        }
    }

    /// Stores the objects of one file or link as it is on disk and returns
    /// the version that names them, which the caller adds or drops.
    pub(crate) fn store(
        &mut self,
        connection: &mut Connection<'_>,
        repository: &Repository,
        entry: FileEntry,
        found: &Found,
        activity: &Activity,
    ) -> Result<(VersionEntry, FileManifest), BackupError<UploadError>> {
        let (file_id, root_id) = (entry.file_id, entry.root_id);
        self.used = true;
        let mut sink = self.upload.sink(connection);
        let (manifest_id, manifest) = match &found.kind {
            FoundKind::File { size } => {
                let content = File::open(&found.path).map_err(BackupError::Read)?;
                let content = activity.reading(content, found.path.display().to_string(), *size);
                back_up_file(repository, entry, content, &mut OsRandom, &mut sink)?
            }
            FoundKind::Symlink { target } => {
                back_up_symlink(repository, entry, target, &mut OsRandom, &mut sink)?
            }
        };
        let version = VersionEntry::Content {
            file_id,
            root_id,
            manifest_id,
            reference_digest: self
                .manifest_digest(manifest_id)
                .expect("the upload received the manifest that was just stored"),
        };
        Ok((version, manifest))
    }

    /// An object sealed earlier (the offline spool), children first.
    pub(crate) fn store_sealed(
        &mut self,
        connection: &mut Connection<'_>,
        object: SealedObject,
    ) -> Result<(), UploadError> {
        self.used = true;
        self.upload.sink(connection).put(object)
    }

    pub(crate) fn manifest_digest(&self, id: ManifestId) -> Option<ReferenceDigest> {
        self.upload.manifest_digest(id)
    }

    pub(crate) fn push(&mut self, version: VersionEntry) {
        self.versions.push(version);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.versions.is_empty()
    }

    pub(crate) fn is_full(&self) -> bool {
        self.versions.len() == MAX_VERSIONS_PER_COMMIT
    }

    /// Commits what the batch holds and leaves it empty, under a new
    /// upload. The answer has one entry per version, in the order they were
    /// added; an empty batch commits nothing.
    pub(crate) fn commit(
        &mut self,
        connection: &mut Connection<'_>,
    ) -> Result<(Vec<CommittedVersion>, UploadStats), UploadError> {
        if self.versions.is_empty() {
            return Ok((Vec::new(), UploadStats::default()));
        }
        let committed = self.upload.commit(connection, &self.versions)?;
        if committed.len() != self.versions.len() {
            return Err(UploadError::UnexpectedAnswer);
        }
        let stats = self.upload.stats();
        *self = Self::begin(self.identity);
        Ok((committed, stats))
    }

    /// Gives back the reservations of a batch that will not be committed,
    /// now instead of in a day. Objects stored for a version that was
    /// dropped are the server's to collect from then on. A batch that was
    /// given nothing has nothing on the server to end.
    pub(crate) fn abort(self, connection: &mut Connection<'_>) -> Result<(), UploadError> {
        if self.used {
            self.upload.abort(connection)
        } else {
            Ok(())
        }
    }
}
