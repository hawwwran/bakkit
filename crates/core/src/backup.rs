// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turning one file into objects: chunks, chunk lists when there are many,
//! and the manifest that names them.
//!
//! Nothing here touches a filesystem or a network. The caller hands in a
//! reader and receives sealed objects through [`ObjectSink`]; where they go
//! (a server, a test map) is its business.

use std::fmt;
use std::io::{self, Read};

use sha2::{Digest, Sha256};

use crate::chunking::Chunker;
use crate::ids::{ChunkListId, FileId, ManifestId, ObjectId, RootId};
use crate::manifest::{
    self, ChunkLayout, ChunkListRef, ChunkRef, FileKind, FileManifest, MAX_INLINE_CHUNKS,
    ManifestError, SHA256_OF_NOTHING,
};
use crate::object::{Repository, SealError};
use crate::random::{self, RandomSource};
use crate::references::{self, ReferenceDigest};

/// The most objects one object written here refers to: the server's limit
/// per object (ADR 0009, section 2). A manifest lists up to this many chunks
/// or chunk lists and a chunk list up to this many chunks, which is below
/// what the format allows a reader to accept.
pub const MAX_REFERENCES_PER_OBJECT: usize = 4096;
const _: () = assert!(MAX_INLINE_CHUNKS <= MAX_REFERENCES_PER_OBJECT);

/// One object ready to be stored, with what a server has to know about it
/// besides its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedObject {
    pub id: ObjectId,
    pub blob: Vec<u8>,
    /// The objects its plaintext names, in the plaintext's order.
    pub references: Vec<ObjectId>,
    pub reference_digest: ReferenceDigest,
}

/// Receives sealed objects, every object after the ones it refers to. The
/// same ID always arrives with the same bytes, so a sink may skip an object
/// it already holds.
pub trait ObjectSink {
    type Error;

    fn put(&mut self, object: SealedObject) -> Result<(), Self::Error>;
}

/// Where a file belongs and the metadata restored with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub root_id: RootId,
    pub file_id: FileId,
    pub relative_path: String,
    pub mode: u32,
    pub mtime_ns: i64,
}

#[derive(Debug)]
pub enum BackupError<E> {
    Read(io::Error),
    Store(E),
    Manifest(ManifestError),
    Seal(SealError),
}

/// The SHA-256 of `content` read to its end: what a file's manifest records
/// as `content_sha256`.
pub fn content_sha256(mut content: impl Read) -> io::Result<[u8; 32]> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match content.read(&mut buffer) {
            Ok(0) => return Ok(digest.finalize().into()),
            Ok(length) => digest.update(&buffer[..length]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Reads `content` to its end and stores it as one file version. The
/// manifest is stored last, so a sink that failed half-way holds chunks that
/// nothing refers to and never a manifest with missing chunks.
pub fn back_up_file<R: Read, K: ObjectSink>(
    repository: &Repository,
    entry: FileEntry,
    content: R,
    random: &mut dyn RandomSource,
    sink: &mut K,
) -> Result<(ManifestId, FileManifest), BackupError<K::Error>> {
    back_up_file_with_limits(
        repository,
        entry,
        content,
        random,
        sink,
        MAX_INLINE_CHUNKS,
        MAX_REFERENCES_PER_OBJECT,
    )
}

/// The limits are parameters so that tests reach the chunk-list layout
/// without a file of several gigabytes. Smaller limits still produce
/// manifests that every reader accepts.
pub(crate) fn back_up_file_with_limits<R: Read, K: ObjectSink>(
    repository: &Repository,
    entry: FileEntry,
    content: R,
    random: &mut dyn RandomSource,
    sink: &mut K,
    inline_limit: usize,
    list_limit: usize,
) -> Result<(ManifestId, FileManifest), BackupError<K::Error>> {
    manifest::validate_relative_path(&entry.relative_path)
        .map_err(|error| BackupError::Manifest(ManifestError::Path(error)))?;

    let mut digest = Sha256::new();
    let mut size: u64 = 0;
    let mut pending: Vec<ChunkRef> = Vec::new();
    let mut lists: Vec<(ChunkListRef, ReferenceDigest)> = Vec::new();

    for chunk in Chunker::new(content) {
        let chunk = chunk.map_err(BackupError::Read)?;
        if pending.len() == list_limit {
            lists.push(store_chunk_list(repository, &pending, random, sink)?);
            pending.clear();
        }
        digest.update(&chunk);
        size += chunk.len() as u64;
        let (id, blob) = repository.seal_chunk(&chunk).map_err(BackupError::Seal)?;
        sink.put(SealedObject {
            id: id.into(),
            blob,
            references: Vec::new(),
            reference_digest: references::chunk_digest(id),
        })
        .map_err(BackupError::Store)?;
        pending.push(ChunkRef {
            id,
            plain_len: chunk.len() as u32,
        });
    }

    let (layout, children) = if lists.is_empty() && pending.len() <= inline_limit {
        let children = chunk_children(&pending);
        (ChunkLayout::Inline(pending), children)
    } else {
        lists.push(store_chunk_list(repository, &pending, random, sink)?);
        if lists.len() > MAX_REFERENCES_PER_OBJECT {
            return Err(BackupError::Manifest(ManifestError::TooManyChunkLists));
        }
        let children = lists
            .iter()
            .map(|(list, digest)| (list.id.into(), *digest))
            .collect();
        let lists = lists.into_iter().map(|(list, _)| list).collect();
        (ChunkLayout::ChunkLists(lists), children)
    };
    let manifest = FileManifest {
        root_id: entry.root_id,
        file_id: entry.file_id,
        kind: FileKind::File,
        relative_path: entry.relative_path,
        mode: entry.mode,
        mtime_ns: entry.mtime_ns,
        size,
        content_sha256: digest.finalize().into(),
        layout,
    };
    let id = store_manifest(repository, &manifest, &children, random, sink)?;
    Ok((id, manifest))
}

fn chunk_children(chunks: &[ChunkRef]) -> Vec<(ObjectId, ReferenceDigest)> {
    chunks
        .iter()
        .map(|chunk| (chunk.id.into(), references::chunk_digest(chunk.id)))
        .collect()
}

/// Stores a symbolic link as its target. The link is never followed.
pub fn back_up_symlink<K: ObjectSink>(
    repository: &Repository,
    entry: FileEntry,
    target: &[u8],
    random: &mut dyn RandomSource,
    sink: &mut K,
) -> Result<(ManifestId, FileManifest), BackupError<K::Error>> {
    let manifest = FileManifest {
        root_id: entry.root_id,
        file_id: entry.file_id,
        kind: FileKind::Symlink {
            target: target.to_vec(),
        },
        relative_path: entry.relative_path,
        mode: entry.mode,
        mtime_ns: entry.mtime_ns,
        size: 0,
        content_sha256: SHA256_OF_NOTHING,
        layout: ChunkLayout::Inline(Vec::new()),
    };
    let id = store_manifest(repository, &manifest, &[], random, sink)?;
    Ok((id, manifest))
}

fn store_manifest<K: ObjectSink>(
    repository: &Repository,
    manifest: &FileManifest,
    children: &[(ObjectId, ReferenceDigest)],
    random: &mut dyn RandomSource,
    sink: &mut K,
) -> Result<ManifestId, BackupError<K::Error>> {
    let plaintext = manifest.encode().map_err(BackupError::Manifest)?;
    let id = ManifestId::from_bytes(random::array(random));
    store_parent(repository, id.into(), &plaintext, children, sink)?;
    Ok(id)
}

fn store_parent<K: ObjectSink>(
    repository: &Repository,
    id: ObjectId,
    plaintext: &[u8],
    children: &[(ObjectId, ReferenceDigest)],
    sink: &mut K,
) -> Result<(), BackupError<K::Error>> {
    let blob = repository.seal(id, plaintext).map_err(BackupError::Seal)?;
    sink.put(SealedObject {
        id,
        blob,
        references: children.iter().map(|(child, _)| *child).collect(),
        reference_digest: references::reference_digest(id, children),
    })
    .map_err(BackupError::Store)
}

fn store_chunk_list<K: ObjectSink>(
    repository: &Repository,
    chunks: &[ChunkRef],
    random: &mut dyn RandomSource,
    sink: &mut K,
) -> Result<(ChunkListRef, ReferenceDigest), BackupError<K::Error>> {
    let plaintext = manifest::encode_chunk_list(chunks).map_err(BackupError::Manifest)?;
    let plain_bytes = manifest::total_plain_len(chunks).map_err(BackupError::Manifest)?;
    let id = ChunkListId::from_bytes(random::array(random));
    let children = chunk_children(chunks);
    store_parent(repository, id.into(), &plaintext, &children, sink)?;
    let list = ChunkListRef {
        id,
        chunk_count: chunks.len() as u32,
        plain_bytes,
    };
    Ok((list, references::reference_digest(id.into(), &children)))
}

impl<E: fmt::Display> fmt::Display for BackupError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(f, "cannot read the file: {error}"),
            Self::Store(error) => write!(f, "cannot store an object: {error}"),
            Self::Manifest(error) => write!(f, "{error}"),
            Self::Seal(error) => write!(f, "{error}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for BackupError<E> {}
