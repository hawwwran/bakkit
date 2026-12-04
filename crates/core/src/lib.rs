// SPDX-License-Identifier: AGPL-3.0-or-later
//! Repository object format, chunking, deduplication, encryption, manifests and
//! restore.
//!
//! This crate builds for native Linux and `wasm32-unknown-unknown`, so it must
//! not depend on GUI, filesystem-watch, HTTP or other platform crates. The
//! browser recovery app and the desktop client share it; neither may carry a
//! second implementation of the format or the cryptography.
//!
//! The format is specified in `docs/adr/0007-format-v1-keys-nonces-objects.md`.

mod aead;
mod backup;
mod chunking;
mod encoding;
#[cfg(test)]
mod end_to_end;
mod envelope;
mod ids;
mod manifest;
mod object;
mod phrase;
mod random;
mod references;
mod restore;
mod secrets;
mod vault;
mod zip;

pub use backup::{
    BackupError, FileEntry, MAX_REFERENCES_PER_OBJECT, ObjectSink, SealedObject, back_up_file,
    back_up_symlink, content_sha256,
};
pub use chunking::{AVERAGE_CHUNK_LEN, Chunker, MIN_CHUNK_LEN};
pub use encoding::{DecodeError, Writer as CanonicalWriter};
pub use envelope::{
    ENVELOPE_LEN, EnvelopeBinding, EnvelopeError, KdfParams, open_envelope, read_kdf_params,
    seal_envelope,
};
pub use ids::{
    AccountId, ChunkId, ChunkListId, FileId, ManifestId, ObjectId, ObjectType, RepositoryId, RootId,
};
pub use manifest::{
    ChunkLayout, ChunkListRef, ChunkRef, FileKind, FileManifest, ManifestError, PathError,
    validate_relative_path,
};
pub use object::{MAX_CHUNK_LEN, OpenError, Repository, SealError};
pub use phrase::{PhraseError, RECOVERY_WORD_COUNT, RecoverySecret};
pub use random::{OsRandom, RandomSource};
pub use references::{ContentReferences, REFERENCE_DIGEST_LEN, ReferenceDigest, reference_digest};
pub use restore::{
    ContentReader, Inconsistency, ObjectSource, RestoreError, read_manifest, restore_content,
};
pub use secrets::RepositorySecrets;
pub use vault::{
    DeviceKeys, MIN_UNLOCK_SECRET_LEN, VAULT_LEN, VaultBinding, VaultError, open_vault, seal_vault,
};

/// Version of the on-server repository format this build reads and writes.
/// Versioned separately from the HTTP API (`bakkit_protocol::API_VERSION`).
pub const REPOSITORY_FORMAT_VERSION: u32 = 1;
pub use zip::{Crc32, ZipNameError, ZipWriter};
