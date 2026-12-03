// SPDX-License-Identifier: AGPL-3.0-or-later
//! The reference digest of a stored object
//! (`docs/adr/0009-uploads-commits-storage-quota.md`, section 2).
//!
//! The server keeps the graph of which object refers to which, without being
//! able to read any of them. The digest of a manifest covers every object
//! the file version needs, in order. The writer computes it from what it
//! stores, the server from what was declared to it and the restorer from
//! what it decrypted; a version whose three digests agree has the graph on
//! the server that the writer meant.

use sha2::{Digest, Sha256};

use crate::encoding::Writer;
use crate::ids::{ChunkId, ManifestId, ObjectId};

pub const REFERENCE_DIGEST_LEN: usize = 32;

pub type ReferenceDigest = [u8; REFERENCE_DIGEST_LEN];

/// `children` are the objects the object's plaintext names, in its order,
/// each with its own digest.
pub fn reference_digest(id: ObjectId, children: &[(ObjectId, ReferenceDigest)]) -> ReferenceDigest {
    let mut encoded = Writer::new("bakkit/v1/references")
        .u8(id.object_type() as u8)
        .bytes(id.as_bytes())
        .count(children.len());
    for (child, digest) in children {
        encoded = encoded
            .u8(child.object_type() as u8)
            .bytes(child.as_bytes())
            .fixed(digest);
    }
    Sha256::digest(encoded.finish()).into()
}

/// A chunk refers to nothing.
pub(crate) fn chunk_digest(id: ChunkId) -> ReferenceDigest {
    reference_digest(id.into(), &[])
}

/// The objects a restored file version named, as the restorer found them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContentReferences(pub(crate) Vec<(ObjectId, ReferenceDigest)>);

impl ContentReferences {
    /// The digest the manifest with this ID has when these are its
    /// references: what the version's record on the server must name.
    pub fn digest(&self, manifest: ManifestId) -> ReferenceDigest {
        reference_digest(manifest.into(), &self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ChunkListId;

    #[test]
    fn the_digest_covers_identity_order_and_everything_below() {
        let manifest = ObjectId::Manifest(ManifestId::from_bytes([1; 16]));
        let first = ChunkId::from_bytes([2; 32]);
        let second = ChunkId::from_bytes([3; 32]);
        let leaf = |id: ChunkId| (ObjectId::from(id), chunk_digest(id));
        let digest = reference_digest(manifest, &[leaf(first), leaf(second)]);

        assert_ne!(
            digest,
            reference_digest(manifest, &[leaf(second), leaf(first)])
        );
        assert_ne!(digest, reference_digest(manifest, &[leaf(first)]));
        assert_ne!(
            digest,
            reference_digest(
                ObjectId::Manifest(ManifestId::from_bytes([9; 16])),
                &[leaf(first), leaf(second)]
            )
        );

        // A change two levels down changes the manifest's digest.
        let list = ChunkListId::from_bytes([4; 16]);
        let through_list = |chunks: &[ChunkId]| {
            let children: Vec<_> = chunks.iter().copied().map(leaf).collect();
            reference_digest(
                manifest,
                &[(list.into(), reference_digest(list.into(), &children))],
            )
        };
        assert_ne!(through_list(&[first, second]), through_list(&[first]));
        // The same chunks inline and through a list are different graphs.
        assert_ne!(through_list(&[first, second]), digest);
    }
}
