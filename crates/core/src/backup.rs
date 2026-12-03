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
    self, ChunkLayout, ChunkListRef, ChunkRef, FileKind, FileManifest, MAX_CHUNKS_PER_LIST,
    MAX_INLINE_CHUNKS, ManifestError, SHA256_OF_NOTHING,
};
use crate::object::{Repository, SealError};
use crate::random::{self, RandomSource};

/// Receives sealed objects. The same ID always arrives with the same bytes,
/// so a sink may skip an object it already holds.
pub trait ObjectSink {
    type Error;

    fn put(&mut self, id: ObjectId, blob: Vec<u8>) -> Result<(), Self::Error>;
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
        MAX_CHUNKS_PER_LIST,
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
    let mut lists: Vec<ChunkListRef> = Vec::new();

    for chunk in Chunker::new(content) {
        let chunk = chunk.map_err(BackupError::Read)?;
        if pending.len() == list_limit {
            lists.push(store_chunk_list(repository, &pending, random, sink)?);
            pending.clear();
        }
        digest.update(&chunk);
        size += chunk.len() as u64;
        let (id, blob) = repository.seal_chunk(&chunk).map_err(BackupError::Seal)?;
        sink.put(id.into(), blob).map_err(BackupError::Store)?;
        pending.push(ChunkRef {
            id,
            plain_len: chunk.len() as u32,
        });
    }

    let layout = if lists.is_empty() && pending.len() <= inline_limit {
        ChunkLayout::Inline(pending)
    } else {
        lists.push(store_chunk_list(repository, &pending, random, sink)?);
        ChunkLayout::ChunkLists(lists)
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
    let id = store_manifest(repository, &manifest, random, sink)?;
    Ok((id, manifest))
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
    let id = store_manifest(repository, &manifest, random, sink)?;
    Ok((id, manifest))
}

fn store_manifest<K: ObjectSink>(
    repository: &Repository,
    manifest: &FileManifest,
    random: &mut dyn RandomSource,
    sink: &mut K,
) -> Result<ManifestId, BackupError<K::Error>> {
    let plaintext = manifest.encode().map_err(BackupError::Manifest)?;
    let id = ManifestId::from_bytes(random::array(random));
    let blob = repository
        .seal(id.into(), &plaintext)
        .map_err(BackupError::Seal)?;
    sink.put(id.into(), blob).map_err(BackupError::Store)?;
    Ok(id)
}

fn store_chunk_list<K: ObjectSink>(
    repository: &Repository,
    chunks: &[ChunkRef],
    random: &mut dyn RandomSource,
    sink: &mut K,
) -> Result<ChunkListRef, BackupError<K::Error>> {
    let plaintext = manifest::encode_chunk_list(chunks).map_err(BackupError::Manifest)?;
    let plain_bytes = manifest::total_plain_len(chunks).map_err(BackupError::Manifest)?;
    let id = ChunkListId::from_bytes(random::array(random));
    let blob = repository
        .seal(id.into(), &plaintext)
        .map_err(BackupError::Seal)?;
    sink.put(id.into(), blob).map_err(BackupError::Store)?;
    Ok(ChunkListRef {
        id,
        chunk_count: chunks.len() as u32,
        plain_bytes,
    })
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
