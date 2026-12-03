// SPDX-License-Identifier: AGPL-3.0-or-later
//! Identifiers of format v1 (ADR 0007, section 2). All of them are opaque to
//! the server; none is derived from a file name or path.

use std::fmt;

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident, $length:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name([u8; $length]);

        impl $name {
            pub const LENGTH: usize = $length;

            pub const fn from_bytes(bytes: [u8; $length]) -> Self {
                Self(bytes)
            }

            pub const fn as_bytes(&self) -> &[u8; $length] {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self)
            }
        }
    };
}

id_type!(
    /// Stable server-assigned account identity; survives alias renames.
    AccountId,
    16
);
id_type!(
    /// Identity of one repository; a claim reset creates a new one.
    RepositoryId,
    16
);
id_type!(
    /// Keyed hash of a chunk's plaintext under the repository's dedup key.
    ChunkId,
    32
);
id_type!(
    /// Random identity of one file version's manifest.
    ManifestId,
    16
);
id_type!(
    /// Random identity of one segment of a large file's chunk references.
    ChunkListId,
    16
);
id_type!(
    /// Identity of a watched root folder.
    RootId,
    16
);
id_type!(
    /// Identity of a file within a root, stable across its versions.
    FileId,
    16
);

/// What an object blob holds. The number is part of the format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectType {
    Chunk = 1,
    Manifest = 2,
    ChunkList = 3,
}

impl ObjectType {
    pub(crate) fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(Self::Chunk),
            2 => Some(Self::Manifest),
            3 => Some(Self::ChunkList),
            _ => None,
        }
    }
}

/// The ID of any stored object, with its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectId {
    Chunk(ChunkId),
    Manifest(ManifestId),
    ChunkList(ChunkListId),
}

impl ObjectId {
    pub fn object_type(&self) -> ObjectType {
        match self {
            Self::Chunk(_) => ObjectType::Chunk,
            Self::Manifest(_) => ObjectType::Manifest,
            Self::ChunkList(_) => ObjectType::ChunkList,
        }
    }

    /// The ID a type byte and the bytes of [`Self::as_bytes`] name, for a
    /// client that kept an object outside the repository for a while.
    pub fn from_parts(object_type: u8, bytes: &[u8]) -> Option<Self> {
        Some(match ObjectType::from_byte(object_type)? {
            ObjectType::Chunk => Self::Chunk(ChunkId::from_bytes(bytes.try_into().ok()?)),
            ObjectType::Manifest => Self::Manifest(ManifestId::from_bytes(bytes.try_into().ok()?)),
            ObjectType::ChunkList => {
                Self::ChunkList(ChunkListId::from_bytes(bytes.try_into().ok()?))
            }
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Chunk(id) => id.as_bytes(),
            Self::Manifest(id) => id.as_bytes(),
            Self::ChunkList(id) => id.as_bytes(),
        }
    }
}

impl From<ChunkId> for ObjectId {
    fn from(id: ChunkId) -> Self {
        Self::Chunk(id)
    }
}

impl From<ManifestId> for ObjectId {
    fn from(id: ManifestId) -> Self {
        Self::Manifest(id)
    }
}

impl From<ChunkListId> for ObjectId {
    fn from(id: ChunkListId) -> Self {
        Self::ChunkList(id)
    }
}
