// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reading a file version back from its objects.
//!
//! Every object is authenticated before any of its bytes is used, and the
//! whole file is checked against the size and digest in its manifest at the
//! end. [`restore_content`] writes verified chunks as it goes, so a failure
//! can come after output was written: the caller writes to a temporary place
//! and publishes it only on `Ok`. [`ContentReader`] is the same, a chunk at
//! a time.

use std::fmt;
use std::io::{self, Write};

use sha2::{Digest, Sha256};

use crate::encoding::DecodeError;
use crate::ids::{ManifestId, ObjectId};
use crate::manifest::{self, ChunkLayout, ChunkRef, FileManifest};
use crate::object::{OpenError, Repository};
use crate::references::{self, ContentReferences, ReferenceDigest};

/// Supplies stored objects by ID, from a server or a test map.
pub trait ObjectSource {
    type Error;

    fn get(&mut self, id: ObjectId) -> Result<Vec<u8>, Self::Error>;
}

#[derive(Debug)]
pub enum RestoreError<E> {
    Fetch {
        id: ObjectId,
        error: E,
    },
    /// The object is not what was stored under this ID by a key holder.
    Object {
        id: ObjectId,
        error: OpenError,
    },
    /// Authenticated, but not a valid manifest or chunk list.
    Malformed {
        id: ObjectId,
        error: DecodeError,
    },
    /// The objects are authentic one by one and do not fit together.
    Inconsistent(Inconsistency),
    Write(io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inconsistency {
    ChunkLength,
    ChunkListCount,
    ChunkListBytes,
    FileSize,
    ContentDigest,
}

pub fn read_manifest<S: ObjectSource>(
    repository: &Repository,
    source: &mut S,
    id: ManifestId,
) -> Result<FileManifest, RestoreError<S::Error>> {
    let plaintext = fetch_and_open(repository, source, id.into())?;
    FileManifest::decode(&plaintext).map_err(|error| RestoreError::Malformed {
        id: id.into(),
        error,
    })
}

/// Writes the file's content to `output` and returns only after the size and
/// SHA-256 in the manifest have been confirmed. For a symlink there is no
/// content and nothing is written.
///
/// The answer is what the version referred to, for the caller to compare
/// with the reference digest in the version's record
/// ([`ContentReferences::digest`]).
pub fn restore_content<S: ObjectSource, W: Write>(
    repository: &Repository,
    source: &mut S,
    manifest: &FileManifest,
    output: &mut W,
) -> Result<ContentReferences, RestoreError<S::Error>> {
    let mut reader = ContentReader::new(manifest);
    loop {
        match reader.next_chunk(repository, source)? {
            Some(chunk) => output.write_all(&chunk).map_err(RestoreError::Write)?,
            None => {
                return Ok(reader
                    .into_references()
                    .expect("the reader said that the content is whole"));
            }
        }
    }
}

/// A file's content, one verified chunk at a time, for a caller that has
/// to do something between two chunks: write to a slow place, or stop.
///
/// What [`restore_content`] says holds here: chunks come out before the
/// whole is confirmed, and only the `None` at the end says that the size
/// and the SHA-256 of the manifest were met.
pub struct ContentReader {
    size: u64,
    content_sha256: [u8; 32],
    layout: ChunkLayout,
    digest: Sha256,
    bytes: u64,
    children: Vec<(ObjectId, ReferenceDigest)>,
    /// The chunk or chunk list that comes next.
    next: usize,
    /// The chunk list being read, with the chunk that comes next in it
    /// and the bytes delivered before it began.
    open_list: Option<(Vec<ChunkRef>, usize, u64)>,
    whole: bool,
}

impl ContentReader {
    pub fn new(manifest: &FileManifest) -> Self {
        Self {
            size: manifest.size,
            content_sha256: manifest.content_sha256,
            layout: manifest.layout.clone(),
            digest: Sha256::new(),
            bytes: 0,
            children: Vec::new(),
            next: 0,
            open_list: None,
            whole: false,
        }
    }

    /// Bytes delivered so far.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The next chunk, or `None` once every chunk was delivered and the
    /// whole was confirmed. After an error the reader is of no more use.
    pub fn next_chunk<S: ObjectSource>(
        &mut self,
        repository: &Repository,
        source: &mut S,
    ) -> Result<Option<Vec<u8>>, RestoreError<S::Error>> {
        if self.whole {
            return Ok(None);
        }
        loop {
            if let Some((chunks, at, before)) = &mut self.open_list {
                if let Some(chunk) = chunks.get(*at).copied() {
                    *at += 1;
                    return self.chunk(repository, source, &chunk).map(Some);
                }
                let ChunkLayout::ChunkLists(lists) = &self.layout else {
                    unreachable!("a chunk list is open only in a layout of lists");
                };
                let list = lists[self.next];
                if self.bytes - *before != list.plain_bytes {
                    return Err(RestoreError::Inconsistent(Inconsistency::ChunkListBytes));
                }
                let listed: Vec<_> = chunks.iter().map(leaf).collect();
                self.children.push((
                    list.id.into(),
                    references::reference_digest(list.id.into(), &listed),
                ));
                self.open_list = None;
                self.next += 1;
            }
            match &self.layout {
                ChunkLayout::Inline(chunks) => {
                    let Some(chunk) = chunks.get(self.next).copied() else {
                        break;
                    };
                    self.next += 1;
                    self.children.push(leaf(&chunk));
                    return self.chunk(repository, source, &chunk).map(Some);
                }
                ChunkLayout::ChunkLists(lists) => {
                    let Some(list) = lists.get(self.next).copied() else {
                        break;
                    };
                    let plaintext = fetch_and_open(repository, source, list.id.into())?;
                    let chunks = manifest::decode_chunk_list(&plaintext).map_err(|error| {
                        RestoreError::Malformed {
                            id: list.id.into(),
                            error,
                        }
                    })?;
                    if chunks.len() != list.chunk_count as usize {
                        return Err(RestoreError::Inconsistent(Inconsistency::ChunkListCount));
                    }
                    self.open_list = Some((chunks, 0, self.bytes));
                }
            }
        }
        if self.bytes != self.size {
            return Err(RestoreError::Inconsistent(Inconsistency::FileSize));
        }
        if <[u8; 32]>::from(self.digest.clone().finalize()) != self.content_sha256 {
            return Err(RestoreError::Inconsistent(Inconsistency::ContentDigest));
        }
        self.whole = true;
        Ok(None)
    }

    /// What the version referred to, once [`Self::next_chunk`] has
    /// answered `None`; nothing before that.
    pub fn into_references(self) -> Option<ContentReferences> {
        self.whole.then_some(ContentReferences(self.children))
    }

    fn chunk<S: ObjectSource>(
        &mut self,
        repository: &Repository,
        source: &mut S,
        chunk: &ChunkRef,
    ) -> Result<Vec<u8>, RestoreError<S::Error>> {
        let plaintext = fetch_and_open(repository, source, chunk.id.into())?;
        if plaintext.len() != chunk.plain_len as usize {
            return Err(RestoreError::Inconsistent(Inconsistency::ChunkLength));
        }
        self.digest.update(&plaintext);
        self.bytes += plaintext.len() as u64;
        Ok(plaintext)
    }
}

fn leaf(chunk: &ChunkRef) -> (ObjectId, ReferenceDigest) {
    (chunk.id.into(), references::chunk_digest(chunk.id))
}

fn fetch_and_open<S: ObjectSource>(
    repository: &Repository,
    source: &mut S,
    id: ObjectId,
) -> Result<Vec<u8>, RestoreError<S::Error>> {
    let blob = source
        .get(id)
        .map_err(|error| RestoreError::Fetch { id, error })?;
    repository
        .open(id, &blob)
        .map_err(|error| RestoreError::Object { id, error })
}

impl fmt::Display for Inconsistency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ChunkLength => "a chunk has a different length than its reference says",
            Self::ChunkListCount => {
                "a chunk list has a different number of chunks than its reference says"
            }
            Self::ChunkListBytes => {
                "a chunk list covers a different number of bytes than its reference says"
            }
            Self::FileSize => "the chunks do not add up to the file size",
            Self::ContentDigest => "the restored content does not match the file's SHA-256",
        })
    }
}

impl<E: fmt::Display> fmt::Display for RestoreError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fetch { id, error } => write!(f, "cannot fetch {id:?}: {error}"),
            Self::Object { id, error } => write!(f, "{id:?}: {error}"),
            Self::Malformed { id, error } => write!(f, "{id:?}: {error}"),
            Self::Inconsistent(what) => write!(f, "{what}"),
            Self::Write(error) => write!(f, "cannot write restored data: {error}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for RestoreError<E> {}
