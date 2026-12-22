// SPDX-License-Identifier: AGPL-3.0-or-later
//! The upload and read routes
//! (`docs/adr/0009-uploads-commits-storage-quota.md`).

use bakkit_core::{
    ChunkId, ChunkListId, FileId, ManifestId, ObjectId, ReferenceDigest, RootId, SealedObject,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::hex::{Hex, HexBytes};
use crate::lifecycle::{RemovalReason, VersionState};
use crate::signing::{SIGNATURE_LEN, VersionEntry};

/// Limits of one plan request and of one object (ADR 0009, section 3).
pub const MAX_OBJECTS_PER_PLAN: usize = 256;
pub const MAX_REFERENCES_PER_PLAN: usize = 8192;
pub const MAX_VERSIONS_PER_COMMIT: usize = 256;
pub const MAX_OBJECT_BYTES: usize = 4 * 1024 * 1024 + 1024;

/// Type and ID of an object as they appear in JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectRef {
    #[serde(rename = "type")]
    pub object_type: u8,
    pub id: HexBytes,
}

impl From<ObjectId> for ObjectRef {
    fn from(id: ObjectId) -> Self {
        Self {
            object_type: id.object_type() as u8,
            id: HexBytes(id.as_bytes().to_vec()),
        }
    }
}

impl ObjectRef {
    /// None when the type is unknown or the ID has another length than the
    /// type's.
    pub fn object_id(&self) -> Option<ObjectId> {
        let id = self.id.0.as_slice();
        match self.object_type {
            1 => Some(ChunkId::from_bytes(id.try_into().ok()?).into()),
            2 => Some(ManifestId::from_bytes(id.try_into().ok()?).into()),
            3 => Some(ChunkListId::from_bytes(id.try_into().ok()?).into()),
            _ => None,
        }
    }
}

/// What a client declares about an object before it may send it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanObject {
    #[serde(flatten)]
    pub object: ObjectRef,
    /// Length of the ciphertext.
    pub size: u32,
    /// SHA-256 of the ciphertext.
    pub sha256: Hex<32>,
    pub references: Vec<ObjectRef>,
}

impl PlanObject {
    pub fn of(object: &SealedObject) -> Self {
        Self {
            object: object.id.into(),
            size: u32::try_from(object.blob.len()).expect("a sealed object is far below 4 GiB"),
            sha256: Hex(Sha256::digest(&object.blob).into()),
            references: object.references.iter().copied().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanRequest {
    pub objects: Vec<PlanObject>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanState {
    /// The repository has the object; nothing to send.
    Stored,
    /// Reserved; the client sends the ciphertext.
    Upload,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlanAnswer {
    #[serde(flatten)]
    pub object: ObjectRef,
    pub state: PlanState,
}

/// One answer per planned object, in the order of the request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlanResponse {
    pub objects: Vec<PlanAnswer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StoredObjectResponse {
    pub state: PlanState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionKind {
    Content,
    /// The device states that the source file was deleted.
    Tombstone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommitVersion {
    pub version_id: Hex<16>,
    pub file_id: Hex<16>,
    pub root_id: Hex<16>,
    pub kind: VersionKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_id: Option<Hex<16>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_digest: Option<Hex<32>>,
}

impl From<&VersionEntry> for CommitVersion {
    fn from(entry: &VersionEntry) -> Self {
        match *entry {
            VersionEntry::Content {
                file_id,
                root_id,
                manifest_id,
                reference_digest,
            } => Self {
                version_id: Hex(*manifest_id.as_bytes()),
                file_id: Hex(*file_id.as_bytes()),
                root_id: Hex(*root_id.as_bytes()),
                kind: VersionKind::Content,
                manifest_id: Some(Hex(*manifest_id.as_bytes())),
                reference_digest: Some(Hex(reference_digest)),
            },
            VersionEntry::Tombstone {
                version_id,
                file_id,
                root_id,
            } => Self {
                version_id: Hex(version_id),
                file_id: Hex(*file_id.as_bytes()),
                root_id: Hex(*root_id.as_bytes()),
                kind: VersionKind::Tombstone,
                manifest_id: None,
                reference_digest: None,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommitRequest {
    pub versions: Vec<CommitVersion>,
    /// The device's signature over `Commit::message`.
    pub signature: Hex<SIGNATURE_LEN>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CommittedVersion {
    pub version_id: Hex<16>,
    pub commit_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CommitResponse {
    pub versions: Vec<CommittedVersion>,
}

/// One committed version as the server records it. Everything in it is
/// opaque to the server; names and paths are inside the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VersionRecord {
    /// Orders the versions of a repository; assigned by the server.
    pub commit_seq: u64,
    pub version_id: Hex<16>,
    pub file_id: Hex<16>,
    pub root_id: Hex<16>,
    pub kind: VersionKind,
    pub manifest_id: Option<Hex<16>>,
    pub reference_digest: Option<Hex<32>>,
    /// The device that committed it.
    pub key_id: Hex<16>,
    /// Server time of receipt, UTC, `YYYY-MM-DD hh:mm:ss.ffffff`.
    pub received_at: String,
    pub state: VersionState,
    pub reason: Option<RemovalReason>,
    /// When a pending version may be removed, Unix seconds of the server's clock.
    pub eligible_at: Option<i64>,
}

impl VersionRecord {
    pub fn file_id(&self) -> FileId {
        FileId::from_bytes(self.file_id.0)
    }

    pub fn root_id(&self) -> RootId {
        RootId::from_bytes(self.root_id.0)
    }

    /// The manifest and the reference digest of a content version that
    /// names both, as the server records the values the committing device
    /// signed.
    pub fn content(&self) -> Option<(ManifestId, ReferenceDigest)> {
        match (self.kind, self.manifest_id, self.reference_digest) {
            (VersionKind::Content, Some(manifest), Some(digest)) => {
                Some((ManifestId::from_bytes(manifest.0), digest.0))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VersionsPage {
    pub versions: Vec<VersionRecord>,
    /// Whether to ask again with `after` set to the last `commit_seq`.
    pub more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Usage {
    /// `None`: the server sets no limit.
    pub quota_bytes: Option<u64>,
    pub stored_bytes: u64,
    pub reserved_bytes: u64,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_plan_object_has_the_shape_the_server_reads() {
        let chunk = ObjectId::Chunk(ChunkId::from_bytes([0xc1; 32]));
        let object = SealedObject {
            id: ObjectId::Manifest(ManifestId::from_bytes([0xa1; 16])),
            blob: b"ciphertext".to_vec(),
            references: vec![chunk],
            reference_digest: [0; 32],
        };
        assert_eq!(
            serde_json::to_value(PlanObject::of(&object)).unwrap(),
            json!({
                "type": 2,
                "id": "a1".repeat(16),
                "size": 10,
                "sha256": crate::hex::encode(&Sha256::digest(b"ciphertext")),
                "references": [{"type": 1, "id": "c1".repeat(32)}],
            })
        );
    }

    #[test]
    fn a_tombstone_names_no_manifest() {
        let tombstone = VersionEntry::Tombstone {
            version_id: [7; 16],
            file_id: FileId::from_bytes([8; 16]),
            root_id: RootId::from_bytes([9; 16]),
        };
        assert_eq!(
            serde_json::to_value(CommitVersion::from(&tombstone)).unwrap(),
            json!({
                "version_id": "07".repeat(16), "file_id": "08".repeat(16),
                "root_id": "09".repeat(16), "kind": "tombstone",
            })
        );
        let content = VersionEntry::Content {
            file_id: FileId::from_bytes([8; 16]),
            root_id: RootId::from_bytes([9; 16]),
            manifest_id: ManifestId::from_bytes([6; 16]),
            reference_digest: [5; 32],
        };
        let value = serde_json::to_value(CommitVersion::from(&content)).unwrap();
        assert_eq!(value["version_id"], value["manifest_id"]);
        assert_eq!(value["kind"], "content");
    }

    #[test]
    fn object_references_refuse_ids_of_the_wrong_length() {
        let reference = |object_type, length| ObjectRef {
            object_type,
            id: HexBytes(vec![0; length]),
        };
        assert!(reference(1, 32).object_id().is_some());
        assert!(reference(1, 16).object_id().is_none());
        assert!(reference(2, 16).object_id().is_some());
        assert!(reference(3, 32).object_id().is_none());
        assert!(reference(4, 16).object_id().is_none());
    }

    #[test]
    fn a_version_record_gives_its_manifest_only_when_it_is_content() {
        let record: VersionRecord = serde_json::from_value(json!({
            "commit_seq": 4, "version_id": "01".repeat(16), "file_id": "02".repeat(16),
            "root_id": "03".repeat(16), "kind": "tombstone", "manifest_id": null,
            "reference_digest": null, "key_id": "04".repeat(16),
            "received_at": "2026-01-01 12:00:00.000000",
            "state": "pending", "reason": "source_deleted", "eligible_at": 1_769_817_600,
            "deletion_generation": 1,
        }))
        .unwrap();
        assert_eq!(
            (record.state, record.reason, record.eligible_at),
            (
                VersionState::Pending,
                Some(RemovalReason::SourceDeleted),
                Some(1_769_817_600)
            )
        );
        assert_eq!(record.content(), None);
        assert_eq!(record.file_id(), FileId::from_bytes([2; 16]));
    }
}
