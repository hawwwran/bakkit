// SPDX-License-Identifier: AGPL-3.0-or-later
//! Keys, key IDs and the exact bytes a client signs (ADR 0008).
//!
//! A [`Credential`] signs only a [`Message`], and a message is built only by
//! the functions of this module, so no caller can put a signature on bytes
//! the server would read as something else. Every message starts with its
//! own domain tag and names the server, the account, the repository and the
//! epoch it is meant for.

use std::fmt;
use std::str::FromStr;

use bakkit_core::{
    AccountId, CanonicalWriter, FileId, ManifestId, ReferenceDigest, RepositoryId, RootId,
};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::hex;

pub const PUBLIC_KEY_LEN: usize = 32;
pub const SIGNATURE_LEN: usize = 64;

/// What a registered key is. The number is part of the key ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// One per device; reads and backs up.
    Device = 1,
    /// From the recovery envelope; reads only.
    Read = 2,
    /// From the recovery envelope; authorizes single management operations.
    Management = 3,
}

/// What a session token may do. Backup includes read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Backup = 1,
    Read = 2,
}

/// The audience of every signature: the 16 bytes behind `srv_...`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ServerId([u8; 16]);

impl ServerId {
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl FromStr for ServerId {
    type Err = InvalidServerId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.strip_prefix("srv_")
            .and_then(hex::decode)
            .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
            .map(Self)
            .ok_or(InvalidServerId)
    }
}

impl fmt::Display for ServerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "srv_{}", hex::encode(&self.0))
    }
}

impl fmt::Debug for ServerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServerId({self})")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidServerId;

impl fmt::Display for InvalidServerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a server ID is \"srv_\" followed by 32 lowercase hex digits")
    }
}

impl std::error::Error for InvalidServerId {}

/// Names a public key in one role: the first 16 bytes of
/// SHA-256("bakkit/v1/key-id" 0x00 ‖ role ‖ public key).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyId([u8; 16]);

impl KeyId {
    pub fn of(role: Role, public_key: &[u8; PUBLIC_KEY_LEN]) -> Self {
        let encoded = CanonicalWriter::new("bakkit/v1/key-id")
            .u8(role as u8)
            .fixed(public_key)
            .finish();
        let digest = Sha256::digest(encoded);
        Self(digest[..16].try_into().expect("sixteen bytes"))
    }

    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(&self.0))
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId({self})")
    }
}

/// An Ed25519 key in its role. The secret half is erased when this is dropped.
pub struct Credential {
    role: Role,
    key: SigningKey,
}

impl Credential {
    /// The key for a 32-byte seed: a device's own random seed, or one of the
    /// two seeds inside the recovery envelope.
    pub fn from_seed(role: Role, seed: &[u8; 32]) -> Self {
        Self {
            role,
            key: SigningKey::from_bytes(seed),
        }
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn public_key(&self) -> [u8; PUBLIC_KEY_LEN] {
        self.key.verifying_key().to_bytes()
    }

    pub fn key_id(&self) -> KeyId {
        KeyId::of(self.role, &self.public_key())
    }

    pub fn sign(&self, message: &Message) -> [u8; SIGNATURE_LEN] {
        self.key.sign(&message.0).to_bytes()
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Credential({:?}, {})", self.role, self.key_id())
    }
}

/// Canonical bytes to sign. Only this module makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message(Vec<u8>);

impl Message {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Whether `signature` is this message signed by the holder of
    /// `public_key`, by the strict rules that leave no malleable encodings.
    pub fn is_signed_by(
        &self,
        public_key: &[u8; PUBLIC_KEY_LEN],
        signature: &[u8; SIGNATURE_LEN],
    ) -> bool {
        VerifyingKey::from_bytes(public_key).is_ok_and(|key| {
            key.verify_strict(&self.0, &ed25519_dalek::Signature::from_bytes(signature))
                .is_ok()
        })
    }
}

/// A first claim: who claims which account with which keys and envelope.
#[derive(Debug, Clone, Copy)]
pub struct Claim<'a> {
    pub server_id: ServerId,
    pub account_id: AccountId,
    pub epoch: u64,
    pub repository_id: RepositoryId,
    pub idempotency_id: [u8; 16],
    pub management_public_key: [u8; PUBLIC_KEY_LEN],
    pub read_public_key: [u8; PUBLIC_KEY_LEN],
    pub device_public_key: [u8; PUBLIC_KEY_LEN],
    pub envelope: &'a [u8],
}

impl Claim<'_> {
    /// Signed by each of the three keys: proof that the claimant holds them.
    pub fn message(&self) -> Message {
        Message(
            CanonicalWriter::new("bakkit/v1/claim")
                .fixed(&self.server_id.0)
                .fixed(self.account_id.as_bytes())
                .u64(self.epoch)
                .fixed(self.repository_id.as_bytes())
                .fixed(&self.idempotency_id)
                .fixed(&self.management_public_key)
                .fixed(&self.read_public_key)
                .fixed(&self.device_public_key)
                .fixed(&Sha256::digest(self.envelope))
                .finish(),
        )
    }
}

/// Everything a server challenge ties a signature to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChallengeBinding {
    pub server_id: ServerId,
    pub account_id: AccountId,
    pub repository_id: RepositoryId,
    pub epoch: u64,
    pub key_id: KeyId,
    pub challenge_id: [u8; 16],
    pub nonce: [u8; 32],
    /// Unix seconds.
    pub expires_at: i64,
}

impl ChallengeBinding {
    /// Asks for a session of `scope`.
    pub fn session(&self, scope: Scope) -> Message {
        Message(
            CanonicalWriter::new("bakkit/v1/session")
                .fixed(&self.server_id.0)
                .fixed(self.account_id.as_bytes())
                .fixed(self.repository_id.as_bytes())
                .u64(self.epoch)
                .fixed(&self.key_id.0)
                .u8(scope as u8)
                .fixed(&self.challenge_id)
                .fixed(&self.nonce)
                .i64(self.expires_at)
                .finish(),
        )
    }

    /// Authorizes one management operation, decided on the account state
    /// that `generation` names.
    pub fn operation(&self, generation: u64, operation: &Operation) -> Message {
        let mut parameters = generation.to_be_bytes().to_vec();
        let code = match operation {
            Operation::EnrollDevice { device_public_key } => {
                parameters.extend_from_slice(device_public_key);
                1
            }
            Operation::RevokeDevice { device_key_id } => {
                parameters.extend_from_slice(&device_key_id.0);
                2
            }
            Operation::ScheduleClosure {
                deletion_protection_days,
            } => {
                parameters.extend_from_slice(&deletion_protection_days.to_be_bytes());
                3
            }
            Operation::CancelClosure => 4,
            Operation::ScheduleRemoval { version_id } => {
                parameters.extend_from_slice(version_id);
                5
            }
            Operation::RecallVersion { version_id } => {
                parameters.extend_from_slice(version_id);
                6
            }
            Operation::ReleaseHold { version_id } => {
                parameters.extend_from_slice(version_id);
                7
            }
        };
        Message(
            CanonicalWriter::new("bakkit/v1/operation")
                .fixed(&self.server_id.0)
                .fixed(self.account_id.as_bytes())
                .fixed(self.repository_id.as_bytes())
                .u64(self.epoch)
                .fixed(&self.key_id.0)
                .fixed(&self.challenge_id)
                .fixed(&self.nonce)
                .i64(self.expires_at)
                .u8(code)
                .bytes(&parameters)
                .finish(),
        )
    }
}

/// One version of a commit (ADR 0009, section 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionEntry {
    /// A file version. Its ID is its manifest's.
    Content {
        file_id: FileId,
        root_id: RootId,
        manifest_id: ManifestId,
        reference_digest: ReferenceDigest,
    },
    /// The source file was deleted. The ID is random.
    Tombstone {
        version_id: [u8; 16],
        file_id: FileId,
        root_id: RootId,
    },
}

/// The versions a device commits with one upload.
#[derive(Debug, Clone, Copy)]
pub struct Commit<'a> {
    pub server_id: ServerId,
    pub account_id: AccountId,
    pub repository_id: RepositoryId,
    pub epoch: u64,
    pub key_id: KeyId,
    pub upload_id: [u8; 16],
    pub versions: &'a [VersionEntry],
}

impl Commit<'_> {
    /// Signed by the device that owns the upload.
    pub fn message(&self) -> Message {
        let mut message = CanonicalWriter::new("bakkit/v1/commit")
            .fixed(&self.server_id.0)
            .fixed(self.account_id.as_bytes())
            .fixed(self.repository_id.as_bytes())
            .u64(self.epoch)
            .fixed(&self.key_id.0)
            .fixed(&self.upload_id)
            .count(self.versions.len());
        for version in self.versions {
            message = match version {
                VersionEntry::Content {
                    file_id,
                    root_id,
                    manifest_id,
                    reference_digest,
                } => message
                    .fixed(manifest_id.as_bytes())
                    .fixed(file_id.as_bytes())
                    .fixed(root_id.as_bytes())
                    .u8(1)
                    .fixed(manifest_id.as_bytes())
                    .fixed(reference_digest),
                VersionEntry::Tombstone {
                    version_id,
                    file_id,
                    root_id,
                } => message
                    .fixed(version_id)
                    .fixed(file_id.as_bytes())
                    .fixed(root_id.as_bytes())
                    .u8(2)
                    .fixed(&[0; 16])
                    .fixed(&[0; 32]),
            };
        }
        Message(message.finish())
    }
}

/// What the management key can authorize. None of these sets a policy value
/// or removes data: the most one of them does is start the server's delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    EnrollDevice {
        device_public_key: [u8; PUBLIC_KEY_LEN],
    },
    RevokeDevice {
        device_key_id: KeyId,
    },
    /// The days acknowledge the server's deletion-protection delay; a value
    /// other than the server's own is refused.
    ScheduleClosure {
        deletion_protection_days: u32,
    },
    CancelClosure,
    /// Starts the deletion-protection delay for one version.
    ScheduleRemoval {
        version_id: [u8; 16],
    },
    /// Takes a pending version out of removal and holds it.
    RecallVersion {
        version_id: [u8; 16],
    },
    /// Ends a hold: the version is normal history again if the retention
    /// policy keeps it, and starts a full delay otherwise.
    ReleaseHold {
        version_id: [u8; 16],
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> ChallengeBinding {
        ChallengeBinding {
            server_id: ServerId::from_bytes([1; 16]),
            account_id: AccountId::from_bytes([2; 16]),
            repository_id: RepositoryId::from_bytes([3; 16]),
            epoch: 4,
            key_id: KeyId::from_bytes([5; 16]),
            challenge_id: [6; 16],
            nonce: [7; 32],
            expires_at: 8,
        }
    }

    #[test]
    fn server_ids_parse_strictly() {
        let id: ServerId = "srv_000102030405060708090a0b0c0d0e0f".parse().unwrap();
        assert_eq!(id.to_string(), "srv_000102030405060708090a0b0c0d0e0f");
        for bad in [
            "",
            "000102030405060708090a0b0c0d0e0f",
            "srv_000102030405060708090a0b0c0d0e",
            "srv_000102030405060708090A0B0C0D0E0F",
            "srv_000102030405060708090a0b0c0d0e0f00",
        ] {
            assert_eq!(bad.parse::<ServerId>(), Err(InvalidServerId), "{bad:?}");
        }
    }

    /// The role is part of the key ID: one public key registered for two
    /// roles is two different keys to the server.
    #[test]
    fn key_ids_differ_by_role_and_key() {
        let key = Credential::from_seed(Role::Device, &[9; 32]).public_key();
        let ids = [
            KeyId::of(Role::Device, &key),
            KeyId::of(Role::Read, &key),
            KeyId::of(Role::Management, &key),
            KeyId::of(Role::Device, &[0; 32]),
        ];
        for (index, id) in ids.iter().enumerate() {
            assert!(!ids[index + 1..].contains(id));
        }
        assert_eq!(Credential::from_seed(Role::Read, &[9; 32]).key_id(), ids[1]);
    }

    #[test]
    fn a_signature_verifies_only_for_its_message_and_key() {
        let credential = Credential::from_seed(Role::Device, &[9; 32]);
        let message = binding().session(Scope::Backup);
        let signature = credential.sign(&message);

        assert!(message.is_signed_by(&credential.public_key(), &signature));
        assert!(
            !binding()
                .session(Scope::Read)
                .is_signed_by(&credential.public_key(), &signature)
        );
        let other = Credential::from_seed(Role::Device, &[10; 32]);
        assert!(!message.is_signed_by(&other.public_key(), &signature));
        let mut altered = signature;
        altered[0] ^= 1;
        assert!(!message.is_signed_by(&credential.public_key(), &altered));
    }

    /// Every field of a binding changes the bytes, and no two kinds of
    /// message share an encoding.
    #[test]
    fn every_bound_field_changes_the_message() {
        let base = binding();
        let variants = [
            ChallengeBinding {
                server_id: ServerId::from_bytes([0; 16]),
                ..base
            },
            ChallengeBinding {
                account_id: AccountId::from_bytes([0; 16]),
                ..base
            },
            ChallengeBinding {
                repository_id: RepositoryId::from_bytes([0; 16]),
                ..base
            },
            ChallengeBinding { epoch: 0, ..base },
            ChallengeBinding {
                key_id: KeyId::from_bytes([0; 16]),
                ..base
            },
            ChallengeBinding {
                challenge_id: [0; 16],
                ..base
            },
            ChallengeBinding {
                nonce: [0; 32],
                ..base
            },
            ChallengeBinding {
                expires_at: 0,
                ..base
            },
        ];
        let mut messages = vec![
            base.session(Scope::Backup),
            base.session(Scope::Read),
            base.operation(1, &Operation::CancelClosure),
            base.operation(2, &Operation::CancelClosure),
            base.operation(
                1,
                &Operation::ScheduleClosure {
                    deletion_protection_days: 30,
                },
            ),
            base.operation(
                1,
                &Operation::ScheduleClosure {
                    deletion_protection_days: 14,
                },
            ),
            base.operation(
                1,
                &Operation::EnrollDevice {
                    device_public_key: [1; 32],
                },
            ),
            base.operation(
                1,
                &Operation::EnrollDevice {
                    device_public_key: [2; 32],
                },
            ),
            base.operation(
                1,
                &Operation::RevokeDevice {
                    device_key_id: KeyId::from_bytes([1; 16]),
                },
            ),
            base.operation(
                1,
                &Operation::RevokeDevice {
                    device_key_id: KeyId::from_bytes([2; 16]),
                },
            ),
            base.operation(
                1,
                &Operation::ScheduleRemoval {
                    version_id: [1; 16],
                },
            ),
            base.operation(
                1,
                &Operation::ScheduleRemoval {
                    version_id: [2; 16],
                },
            ),
            base.operation(
                1,
                &Operation::RecallVersion {
                    version_id: [1; 16],
                },
            ),
            base.operation(
                1,
                &Operation::ReleaseHold {
                    version_id: [1; 16],
                },
            ),
        ];
        for variant in variants {
            messages.push(variant.session(Scope::Backup));
            messages.push(variant.operation(1, &Operation::CancelClosure));
        }
        for (index, message) in messages.iter().enumerate() {
            assert!(
                !messages[index + 1..].contains(message),
                "message {index} is not unique"
            );
        }
    }
}
