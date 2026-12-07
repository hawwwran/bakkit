// SPDX-License-Identifier: AGPL-3.0-or-later
//! Encrypted object blobs (ADR 0007, sections 4 and 5).
//!
//! An object key belongs to one object ID, and the nonce is derived from the
//! exact input being encrypted. Sealing the same content twice therefore
//! yields the same blob, and no two different inputs can share a key and
//! nonce. Opening checks, in order: bounds and header, the AEAD tag over
//! everything the reader expects, the decompressed length, and for a chunk
//! its content-derived ID. No plaintext is returned before the last check.

use std::fmt;

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::aead::{self, KEY_LEN, NONCE_LEN, TAG_LEN};
use crate::encoding::Writer;
use crate::ids::{AccountId, ChunkId, ObjectId, ObjectType, RepositoryId};
use crate::secrets::RepositorySecrets;

/// Chunks never exceed the maximum of the chunker.
pub const MAX_CHUNK_LEN: usize = 4 * 1024 * 1024;
/// Manifests and chunk lists.
pub(crate) const MAX_METADATA_LEN: usize = 8 * 1024 * 1024;

const FORMAT: u32 = 1;
const MAGIC: &[u8; 4] = b"BKO1";
const HEADER_LEN: usize = MAGIC.len() + 1 + 1 + 4 + NONCE_LEN;
const COMPRESSION_NONE: u8 = 0;
const COMPRESSION_DEFLATE: u8 = 1;
const DEFLATE_LEVEL: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealError {
    /// The plaintext exceeds the bound of its object type.
    TooLarge { limit: usize, found: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// Not an object blob of format v1, or not of the expected type.
    Malformed(&'static str),
    TooLarge,
    /// The tag does not verify: wrong repository, account, ID or type, wrong
    /// key, or altered bytes. These cases are deliberately not told apart.
    Authentication,
    /// Authenticated, but the content does not decompress to its declared length.
    Decompression,
    /// Authenticated, but the content is not the chunk the ID names.
    ChunkIdMismatch,
}

impl fmt::Display for SealError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { limit, found } => {
                write!(f, "object of {found} bytes exceeds the limit of {limit}")
            }
        }
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(what) => write!(f, "not a valid object: {what}"),
            Self::TooLarge => f.write_str("object exceeds the size limit of its type"),
            Self::Authentication => f.write_str("object failed authentication"),
            Self::Decompression => f.write_str("object content does not match its declared length"),
            Self::ChunkIdMismatch => f.write_str("chunk content does not match its ID"),
        }
    }
}

impl std::error::Error for SealError {}
impl std::error::Error for OpenError {}

/// The keys and identity needed to seal and open the objects of one
/// repository.
pub struct Repository {
    account_id: AccountId,
    repository_id: RepositoryId,
    content_master: Zeroizing<[u8; KEY_LEN]>,
    dedup_key: Zeroizing<[u8; KEY_LEN]>,
}

struct ObjectKeys {
    key: Zeroizing<[u8; KEY_LEN]>,
    nonce_key: Zeroizing<[u8; KEY_LEN]>,
}

impl Repository {
    pub fn new(
        account_id: AccountId,
        repository_id: RepositoryId,
        secrets: &RepositorySecrets,
    ) -> Self {
        Self {
            account_id,
            repository_id,
            content_master: secrets.content_master.clone(),
            dedup_key: secrets.dedup_key.clone(),
        }
    }

    /// For a device that holds the data keys and not the whole envelope
    /// (`vault`).
    pub(crate) fn from_data_keys(
        account_id: AccountId,
        repository_id: RepositoryId,
        content_master: &Zeroizing<[u8; KEY_LEN]>,
        dedup_key: &Zeroizing<[u8; KEY_LEN]>,
    ) -> Self {
        Self {
            account_id,
            repository_id,
            content_master: content_master.clone(),
            dedup_key: dedup_key.clone(),
        }
    }

    /// The ID a chunk with this content has in this repository. Keyed, so
    /// the server cannot tell known content by its ID and accounts share no
    /// IDs; the chunks' lengths are another matter (ADR 0007, section 2).
    pub fn chunk_id(&self, plaintext: &[u8]) -> ChunkId {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.dedup_key[..])
            .expect("HMAC accepts a 32-byte key");
        mac.update(b"bakkit/v1/chunk-id\0");
        mac.update(plaintext);
        ChunkId::from_bytes(mac.finalize().into_bytes().into())
    }

    pub fn seal_chunk(&self, plaintext: &[u8]) -> Result<(ChunkId, Vec<u8>), SealError> {
        let id = self.chunk_id(plaintext);
        Ok((id, self.seal(id.into(), plaintext)?))
    }

    pub fn open_chunk(&self, id: ChunkId, blob: &[u8]) -> Result<Vec<u8>, OpenError> {
        self.open(id.into(), blob)
    }

    pub(crate) fn seal(&self, id: ObjectId, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        let limit = max_plaintext_len(id.object_type());
        if plaintext.len() > limit {
            return Err(SealError::TooLarge {
                limit,
                found: plaintext.len(),
            });
        }
        let compressed = compress_to_vec(plaintext, DEFLATE_LEVEL);
        // Stored compressed only when that is strictly smaller, so a reader
        // can bound the input by the declared plaintext length.
        let (compression, input) = if compressed.len() < plaintext.len() {
            (COMPRESSION_DEFLATE, compressed.as_slice())
        } else {
            (COMPRESSION_NONE, plaintext)
        };

        let aad = self.aad(id, compression, plaintext.len(), input.len());
        let keys = self.object_keys(id);
        let nonce = derive_nonce(&keys.nonce_key, &aad, input);
        let body = aead::encrypt(&keys.key, &nonce, &aad, input);

        let mut blob = Vec::with_capacity(HEADER_LEN + body.len());
        blob.extend_from_slice(MAGIC);
        blob.push(id.object_type() as u8);
        blob.push(compression);
        blob.extend_from_slice(&length_field(plaintext.len()));
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&body);
        Ok(blob)
    }

    pub(crate) fn open(&self, id: ObjectId, blob: &[u8]) -> Result<Vec<u8>, OpenError> {
        let limit = max_plaintext_len(id.object_type());
        if blob.len() < HEADER_LEN + TAG_LEN {
            return Err(OpenError::Malformed("shorter than a header and tag"));
        }
        if blob.len() > HEADER_LEN + limit + TAG_LEN {
            return Err(OpenError::TooLarge);
        }
        let (header, body) = blob.split_at(HEADER_LEN);
        if &header[..4] != MAGIC {
            return Err(OpenError::Malformed("wrong magic"));
        }
        if ObjectType::from_byte(header[4]) != Some(id.object_type()) {
            return Err(OpenError::Malformed("not the expected object type"));
        }
        let compression = header[5];
        let plain_len = u32::from_be_bytes(header[6..10].try_into().expect("four bytes")) as usize;
        if plain_len > limit {
            return Err(OpenError::TooLarge);
        }
        let input_len = body.len() - TAG_LEN;
        match compression {
            COMPRESSION_NONE if input_len == plain_len => {}
            COMPRESSION_DEFLATE if input_len < plain_len => {}
            COMPRESSION_NONE | COMPRESSION_DEFLATE => {
                return Err(OpenError::Malformed("length does not fit the compression"));
            }
            _ => return Err(OpenError::Malformed("unknown compression")),
        }
        let nonce: [u8; NONCE_LEN] = header[10..].try_into().expect("twelve bytes");

        let aad = self.aad(id, compression, plain_len, input_len);
        let keys = self.object_keys(id);
        let input =
            aead::decrypt(&keys.key, &nonce, &aad, body).map_err(|_| OpenError::Authentication)?;

        let plaintext = if compression == COMPRESSION_DEFLATE {
            // The limit makes the decoder stop instead of growing its output
            // past the declared length, whatever the input expands to.
            decompress_to_vec_with_limit(&input, plain_len).map_err(|_| OpenError::Decompression)?
        } else {
            input
        };
        if plaintext.len() != plain_len {
            return Err(OpenError::Decompression);
        }
        if let ObjectId::Chunk(expected) = id
            && self.chunk_id(&plaintext) != expected
        {
            return Err(OpenError::ChunkIdMismatch);
        }
        Ok(plaintext)
    }

    fn object_keys(&self, id: ObjectId) -> ObjectKeys {
        let hkdf = Hkdf::<Sha256>::new(
            Some(self.repository_id.as_bytes()),
            &self.content_master[..],
        );
        let derive = |domain: &str| {
            let info = Writer::new(domain)
                .u8(id.object_type() as u8)
                .bytes(id.as_bytes())
                .finish();
            let mut key = Zeroizing::new([0; KEY_LEN]);
            hkdf.expand(&info, &mut key[..])
                .expect("32 bytes is a valid HKDF-SHA-256 output length");
            key
        };
        ObjectKeys {
            key: derive("bakkit/v1/object-key"),
            nonce_key: derive("bakkit/v1/object-nonce-key"),
        }
    }

    /// Associated data: never stored, rebuilt by the reader from what it
    /// expects, so an object moved to another account, repository, type or
    /// ID fails authentication.
    fn aad(&self, id: ObjectId, compression: u8, plain_len: usize, input_len: usize) -> Vec<u8> {
        Writer::new("bakkit/v1/object-aad")
            .u32(FORMAT)
            .fixed(self.account_id.as_bytes())
            .fixed(self.repository_id.as_bytes())
            .u8(id.object_type() as u8)
            .bytes(id.as_bytes())
            .u8(compression)
            .fixed(&length_field(plain_len))
            .fixed(&length_field(input_len))
            .finish()
    }
}

fn max_plaintext_len(object_type: ObjectType) -> usize {
    match object_type {
        ObjectType::Chunk => MAX_CHUNK_LEN,
        ObjectType::Manifest | ObjectType::ChunkList => MAX_METADATA_LEN,
    }
}

fn length_field(length: usize) -> [u8; 4] {
    u32::try_from(length)
        .expect("object lengths are bounded far below 4 GiB")
        .to_be_bytes()
}

/// The nonce is a keyed function of everything that is encrypted and
/// authenticated: a different input cannot get the same nonce (short of a
/// 96-bit collision), and the same input gets the same ciphertext.
fn derive_nonce(nonce_key: &[u8; KEY_LEN], aad: &[u8], input: &[u8]) -> [u8; NONCE_LEN] {
    let mut mac = Hmac::<Sha256>::new_from_slice(nonce_key).expect("HMAC accepts a 32-byte key");
    mac.update(&length_field(aad.len()));
    mac.update(aad);
    mac.update(&length_field(input.len()));
    mac.update(input);
    let digest = mac.finalize().into_bytes();
    digest[..NONCE_LEN].try_into().expect("twelve bytes")
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::secrets::SECRETS_LEN;

    pub(crate) const ACCOUNT: AccountId = AccountId::from_bytes([0xa1; 16]);
    pub(crate) const REPOSITORY: RepositoryId = RepositoryId::from_bytes([0xb2; 16]);

    /// Fixed public test secrets: bytes 0x00..0x7f.
    pub(crate) fn secrets() -> RepositorySecrets {
        let mut bytes = [0; SECRETS_LEN];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = index as u8;
        }
        RepositorySecrets::from_bytes(&bytes)
    }

    pub(crate) fn repository() -> Repository {
        Repository::new(ACCOUNT, REPOSITORY, &secrets())
    }

    /// Deterministic bytes that DEFLATE cannot shrink.
    pub(crate) fn incompressible(length: usize, seed: u64) -> Vec<u8> {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect()
    }

    impl Repository {
        /// Builds a blob from an arbitrary compression byte, declared length
        /// and AEAD input, as a client with the keys but a different or
        /// hostile encoder could.
        pub(crate) fn seal_raw(
            &self,
            id: ObjectId,
            compression: u8,
            plain_len: usize,
            input: &[u8],
        ) -> Vec<u8> {
            let aad = self.aad(id, compression, plain_len, input.len());
            let keys = self.object_keys(id);
            let nonce = derive_nonce(&keys.nonce_key, &aad, input);
            let mut blob = MAGIC.to_vec();
            blob.push(id.object_type() as u8);
            blob.push(compression);
            blob.extend_from_slice(&length_field(plain_len));
            blob.extend_from_slice(&nonce);
            blob.extend_from_slice(&aead::encrypt(&keys.key, &nonce, &aad, input));
            blob
        }

        pub(crate) fn object_key_for_audit(&self, id: ObjectId) -> [u8; KEY_LEN] {
            *self.object_keys(id).key
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::testing::*;
    use super::*;
    use crate::aead::audit;
    use crate::ids::{ChunkListId, ManifestId};

    const TEXT: &[u8] = b"The quick brown fox jumps over the lazy dog. The quick brown fox jumps over the lazy dog.";

    #[test]
    fn chunks_of_every_shape_round_trip() {
        let repository = repository();
        let cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            vec![0x42],
            TEXT.to_vec(),
            incompressible(1000, 1),
            vec![0; 1024 * 1024],
            incompressible(MAX_CHUNK_LEN, 2),
            vec![7; MAX_CHUNK_LEN],
        ];
        for plaintext in cases {
            let (id, blob) = repository.seal_chunk(&plaintext).unwrap();
            assert_eq!(id, repository.chunk_id(&plaintext));
            assert_eq!(
                repository.open_chunk(id, &blob).unwrap(),
                plaintext,
                "{} bytes",
                plaintext.len()
            );
            assert!(
                blob.len() <= HEADER_LEN + plaintext.len() + TAG_LEN,
                "never larger than stored raw"
            );
        }
    }

    #[test]
    fn compression_is_used_only_when_it_shrinks_the_input() {
        let repository = repository();
        let (_, compressible) = repository.seal_chunk(&vec![0; 100_000]).unwrap();
        assert_eq!(compressible[5], COMPRESSION_DEFLATE);
        assert!(compressible.len() < 1000);

        let (_, random) = repository.seal_chunk(&incompressible(100_000, 3)).unwrap();
        assert_eq!(random[5], COMPRESSION_NONE);
        assert_eq!(random.len(), HEADER_LEN + 100_000 + TAG_LEN);

        let (_, empty) = repository.seal_chunk(&[]).unwrap();
        assert_eq!(empty[5], COMPRESSION_NONE);
        assert_eq!(empty.len(), HEADER_LEN + TAG_LEN);
    }

    #[test]
    fn blob_header_is_the_documented_layout() {
        let (_, blob) = repository().seal_chunk(TEXT).unwrap();
        assert_eq!(&blob[..4], b"BKO1");
        assert_eq!(blob[4], 1, "type chunk");
        assert_eq!(
            u32::from_be_bytes(blob[6..10].try_into().unwrap()) as usize,
            TEXT.len()
        );
        assert_eq!(HEADER_LEN, 22);
    }

    /// C11: a retry, and a second device holding the same secrets, reproduce
    /// the object bit for bit instead of encrypting again under a new nonce.
    #[test]
    fn sealing_again_and_sealing_on_another_device_give_the_same_blob() {
        let first_device = repository();
        let second_device = Repository::new(ACCOUNT, REPOSITORY, &secrets());
        let (id, blob) = first_device.seal_chunk(TEXT).unwrap();
        assert_eq!(first_device.seal_chunk(TEXT).unwrap(), (id, blob.clone()));
        assert_eq!(second_device.seal_chunk(TEXT).unwrap(), (id, blob));
    }

    /// C11: the same object ID encrypted from a different input (another
    /// encoder's compression, or stored raw) must not reuse the nonce. The
    /// audit in `aead::encrypt` would abort this test on a reuse.
    #[test]
    fn a_different_input_under_the_same_object_id_gets_a_different_nonce() {
        let repository = repository();
        let plaintext = vec![0x55; 50_000];
        let id = repository.chunk_id(&plaintext);

        let (_, compressed) = repository.seal_chunk(&plaintext).unwrap();
        let raw = repository.seal_raw(id.into(), COMPRESSION_NONE, plaintext.len(), &plaintext);
        let other_encoder = repository.seal_raw(
            id.into(),
            COMPRESSION_DEFLATE,
            plaintext.len(),
            &compress_to_vec(&plaintext, 1),
        );

        let nonce = |blob: &[u8]| blob[10..22].to_vec();
        assert_ne!(nonce(&compressed), nonce(&raw));
        assert_ne!(nonce(&compressed), nonce(&other_encoder));
        assert_ne!(nonce(&raw), nonce(&other_encoder));
        for blob in [&compressed, &raw, &other_encoder] {
            assert_eq!(repository.open_chunk(id, blob).unwrap(), plaintext);
        }

        let key_use = audit::key_use(&repository.object_key_for_audit(id.into()));
        assert_eq!(
            key_use.nonces.len(),
            3,
            "three inputs, three nonces under this object key"
        );
        assert!(key_use.largest_input <= aead::MAX_INPUT);
    }

    /// C11: each object ID has its own key, so no key sees more than the few
    /// encodings of one object.
    #[test]
    fn every_object_id_and_type_has_its_own_key() {
        let repository = repository();
        let same_bytes = [0x77; 16];
        let ids: [ObjectId; 4] = [
            repository.chunk_id(b"one").into(),
            repository.chunk_id(b"two").into(),
            ManifestId::from_bytes(same_bytes).into(),
            ChunkListId::from_bytes(same_bytes).into(),
        ];
        let keys: Vec<_> = ids
            .iter()
            .map(|id| repository.object_key_for_audit(*id))
            .collect();
        for (index, key) in keys.iter().enumerate() {
            assert!(!keys[index + 1..].contains(key), "key {index} repeats");
            assert_ne!(key[..], secrets().content_master[..]);
        }

        let other_repository =
            Repository::new(ACCOUNT, RepositoryId::from_bytes([0xb3; 16]), &secrets());
        assert_ne!(other_repository.object_key_for_audit(ids[2]), keys[2]);
    }

    /// C11: concurrent writers, same and different content.
    #[test]
    fn concurrent_sealing_is_deterministic_and_never_reuses_a_nonce() {
        let repository = std::sync::Arc::new(repository());
        let shared = incompressible(4096, 9);
        let handles: Vec<_> = (0..8u64)
            .map(|thread| {
                let repository = repository.clone();
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let mut blobs = Vec::new();
                    for round in 0..50 {
                        blobs.push(repository.seal_chunk(&shared).unwrap());
                        blobs.push(
                            repository
                                .seal_chunk(&incompressible(512, thread * 1000 + round))
                                .unwrap(),
                        );
                    }
                    blobs
                })
            })
            .collect();
        let expected = repository.seal_chunk(&shared).unwrap();
        for handle in handles {
            let blobs = handle
                .join()
                .expect("no nonce-reuse panic in a writer thread");
            assert!(blobs.iter().step_by(2).all(|blob| *blob == expected));
        }
    }

    /// C03: every single flipped bit anywhere in the blob is rejected.
    #[test]
    fn any_flipped_bit_in_a_blob_is_rejected() {
        let repository = repository();
        for plaintext in [TEXT.to_vec(), vec![0; 5000]] {
            let (id, blob) = repository.seal_chunk(&plaintext).unwrap();
            for bit in 0..blob.len() * 8 {
                let mut altered = blob.clone();
                altered[bit / 8] ^= 1 << (bit % 8);
                assert!(
                    repository.open_chunk(id, &altered).is_err(),
                    "bit {bit} went unnoticed"
                );
            }
        }
    }

    #[test]
    fn truncated_and_extended_blobs_are_rejected() {
        let repository = repository();
        let (id, blob) = repository.seal_chunk(TEXT).unwrap();
        for kept in 0..blob.len() {
            assert!(
                repository.open_chunk(id, &blob[..kept]).is_err(),
                "{kept} bytes"
            );
        }
        let mut extended = blob.clone();
        extended.push(0);
        assert!(repository.open_chunk(id, &extended).is_err());
    }

    /// C04: an object is bound to its account, repository, type and ID.
    #[test]
    fn an_object_does_not_open_under_another_account_repository_type_or_id() {
        let repository = repository();
        let (id, blob) = repository.seal_chunk(TEXT).unwrap();

        let other_account =
            Repository::new(AccountId::from_bytes([0xa2; 16]), REPOSITORY, &secrets());
        assert_eq!(
            other_account.open_chunk(id, &blob),
            Err(OpenError::Authentication)
        );

        let other_repository =
            Repository::new(ACCOUNT, RepositoryId::from_bytes([0xb3; 16]), &secrets());
        assert_eq!(
            other_repository.open_chunk(id, &blob),
            Err(OpenError::Authentication)
        );

        let (other_id, other_blob) = repository.seal_chunk(b"another chunk").unwrap();
        assert_eq!(
            repository.open_chunk(other_id, &blob),
            Err(OpenError::Authentication)
        );
        assert_eq!(
            repository.open_chunk(id, &other_blob),
            Err(OpenError::Authentication)
        );

        let manifest_id = ManifestId::from_bytes([1; 16]);
        let manifest_blob = repository.seal(manifest_id.into(), TEXT).unwrap();
        let as_chunk_list: ObjectId = ChunkListId::from_bytes([1; 16]).into();
        assert_eq!(
            repository.open(as_chunk_list, &manifest_blob),
            Err(OpenError::Malformed("not the expected object type"))
        );
        // Even with the type byte rewritten, the key and AAD of the other type do not fit.
        let mut retyped = manifest_blob.clone();
        retyped[4] = ObjectType::ChunkList as u8;
        assert_eq!(
            repository.open(as_chunk_list, &retyped),
            Err(OpenError::Authentication)
        );
        assert_eq!(
            repository.open(manifest_id.into(), &manifest_blob).unwrap(),
            TEXT
        );
    }

    /// C04: a holder of the keys cannot pass off content under a chunk ID
    /// that is not derived from that content.
    #[test]
    fn a_validly_encrypted_chunk_under_the_wrong_id_is_rejected() {
        let repository = repository();
        let claimed = repository.chunk_id(b"what the manifest refers to");
        let forged = repository.seal_raw(claimed.into(), COMPRESSION_NONE, 9, b"different");
        assert_eq!(
            repository.open_chunk(claimed, &forged),
            Err(OpenError::ChunkIdMismatch)
        );
    }

    #[test]
    fn other_secrets_do_not_open_the_object() {
        let (id, blob) = repository().seal_chunk(TEXT).unwrap();
        let mut bytes = *secrets().to_bytes();
        bytes[0] ^= 1; // content_master
        let stranger = Repository::new(ACCOUNT, REPOSITORY, &RepositorySecrets::from_bytes(&bytes));
        assert_eq!(
            stranger.open_chunk(id, &blob),
            Err(OpenError::Authentication)
        );
    }

    /// C06: authenticated content that expands past its declared length is
    /// cut off at that length instead of being inflated.
    #[test]
    fn a_decompression_bomb_is_rejected_at_the_declared_length() {
        let repository = repository();
        let id: ObjectId = ManifestId::from_bytes([2; 16]).into();
        let bomb = compress_to_vec(&vec![0; 256 * 1024 * 1024], 9);
        assert!(bomb.len() < 1024 * 1024, "the bomb is small on the wire");

        let declared_small = repository.seal_raw(id, COMPRESSION_DEFLATE, bomb.len() + 1, &bomb);
        assert_eq!(
            repository.open(id, &declared_small),
            Err(OpenError::Decompression)
        );

        let declared_max = repository.seal_raw(id, COMPRESSION_DEFLATE, MAX_METADATA_LEN, &bomb);
        assert_eq!(
            repository.open(id, &declared_max),
            Err(OpenError::Decompression)
        );

        let declared_huge =
            repository.seal_raw(id, COMPRESSION_DEFLATE, MAX_METADATA_LEN + 1, &bomb);
        assert_eq!(
            repository.open(id, &declared_huge),
            Err(OpenError::TooLarge)
        );
    }

    #[test]
    fn content_shorter_than_declared_and_unknown_compression_are_rejected() {
        let repository = repository();
        let id: ObjectId = ManifestId::from_bytes([3; 16]).into();
        let short = repository.seal_raw(
            id,
            COMPRESSION_DEFLATE,
            5000,
            &compress_to_vec(&[0; 4000], 6),
        );
        assert_eq!(repository.open(id, &short), Err(OpenError::Decompression));

        let garbage = repository.seal_raw(id, COMPRESSION_DEFLATE, 5000, &[0xff; 100]);
        assert_eq!(repository.open(id, &garbage), Err(OpenError::Decompression));

        let unknown = repository.seal_raw(id, 2, 4, b"abcd");
        assert_eq!(
            repository.open(id, &unknown),
            Err(OpenError::Malformed("unknown compression"))
        );

        let raw_with_wrong_length = repository.seal_raw(id, COMPRESSION_NONE, 5, b"abcd");
        assert_eq!(
            repository.open(id, &raw_with_wrong_length),
            Err(OpenError::Malformed("length does not fit the compression"))
        );
    }

    #[test]
    fn oversized_objects_are_refused_before_any_cryptography() {
        let repository = repository();
        assert_eq!(
            repository.seal_chunk(&vec![0; MAX_CHUNK_LEN + 1]),
            Err(SealError::TooLarge {
                limit: MAX_CHUNK_LEN,
                found: MAX_CHUNK_LEN + 1
            })
        );
        let id = repository.chunk_id(b"x");
        let oversized = vec![0; HEADER_LEN + MAX_CHUNK_LEN + TAG_LEN + 1];
        assert_eq!(
            repository.open_chunk(id, &oversized),
            Err(OpenError::TooLarge)
        );
    }

    /// RFC 5869, appendix A.1: the HKDF this module derives object keys with.
    #[test]
    fn published_hkdf_sha256_vector_holds() {
        let salt: Vec<u8> = (0x00..=0x0c).collect();
        let info: Vec<u8> = (0xf0..=0xf9).collect();
        let mut output = [0u8; 42];
        Hkdf::<Sha256>::new(Some(&salt), &[0x0b; 22])
            .expand(&info, &mut output)
            .unwrap();
        let hex: String = output.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    /// Key derivation against the independent PHP implementation
    /// (`fixtures/format-v1/vectors.json`, `hash_hkdf`).
    #[test]
    fn object_keys_match_the_reference_vectors() {
        let vectors: serde_json::Value =
            serde_json::from_str(include_str!("../../../fixtures/format-v1/vectors.json")).unwrap();
        let unhex = |value: &serde_json::Value| -> Vec<u8> {
            let text = value.as_str().unwrap();
            (0..text.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
                .collect()
        };
        let secrets: Vec<u8> = [
            "content_master",
            "dedup_key",
            "read_auth_seed",
            "management_auth_seed",
        ]
        .iter()
        .flat_map(|name| unhex(&vectors["secrets"][name]))
        .collect();
        let repository = Repository::new(
            AccountId::from_bytes(unhex(&vectors["account_id"]).try_into().unwrap()),
            RepositoryId::from_bytes(unhex(&vectors["repository_id"]).try_into().unwrap()),
            &RepositorySecrets::from_bytes(secrets.as_slice().try_into().unwrap()),
        );
        let derivations = vectors["object_keys"].as_array().unwrap();
        assert_eq!(derivations.len(), 3);
        for derivation in derivations {
            let id_bytes = unhex(&derivation["id"]);
            let id: ObjectId = match derivation["type"].as_u64().unwrap() {
                1 => ChunkId::from_bytes(id_bytes.try_into().unwrap()).into(),
                2 => ManifestId::from_bytes(id_bytes.try_into().unwrap()).into(),
                3 => ChunkListId::from_bytes(id_bytes.try_into().unwrap()).into(),
                other => panic!("unknown object type {other}"),
            };
            let keys = repository.object_keys(id);
            assert_eq!(keys.key[..], unhex(&derivation["key"])[..], "key of {id:?}");
            assert_eq!(
                keys.nonce_key[..],
                unhex(&derivation["nonce_key"])[..],
                "nonce key of {id:?}"
            );
        }
    }

    /// The server must not be able to recognise known content by its ID.
    #[test]
    fn chunk_ids_depend_on_the_dedup_key_and_not_on_a_plain_hash() {
        use sha2::Digest;
        let repository = repository();
        let id = repository.chunk_id(TEXT);
        assert_ne!(id.as_bytes()[..], Sha256::digest(TEXT)[..]);

        let mut bytes = *secrets().to_bytes();
        bytes[32] ^= 1; // dedup_key
        let other_key =
            Repository::new(ACCOUNT, REPOSITORY, &RepositorySecrets::from_bytes(&bytes));
        assert_ne!(other_key.chunk_id(TEXT), id);
        assert_eq!(repository.chunk_id(TEXT), id);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn any_chunk_round_trips(plaintext in proptest::collection::vec(any::<u8>(), 0..20_000)) {
            let repository = repository();
            let (id, blob) = repository.seal_chunk(&plaintext).unwrap();
            prop_assert_eq!(repository.open_chunk(id, &blob).unwrap(), plaintext);
        }

        /// Parser fuzzing: arbitrary bytes are rejected without a panic.
        #[test]
        fn arbitrary_bytes_never_open(blob in proptest::collection::vec(any::<u8>(), 0..2_000)) {
            let repository = repository();
            let id = repository.chunk_id(b"expected");
            prop_assert!(repository.open_chunk(id, &blob).is_err());
        }

        /// Parser fuzzing: any corruption of a real blob is rejected.
        #[test]
        fn a_corrupted_blob_never_opens(
            plaintext in proptest::collection::vec(any::<u8>(), 1..2_000),
            position in any::<prop::sample::Index>(),
            change in 1..=255u8,
        ) {
            let repository = repository();
            let (id, mut blob) = repository.seal_chunk(&plaintext).unwrap();
            let position = position.index(blob.len());
            blob[position] ^= change;
            prop_assert!(repository.open_chunk(id, &blob).is_err());
        }
    }
}
