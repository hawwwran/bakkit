// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reading a file version back from its objects.
//!
//! Every object is authenticated before any of its bytes is used, and the
//! whole file is checked against the size and digest in its manifest at the
//! end. [`restore_content`] writes verified chunks as it goes, so a failure
//! can come after output was written: the caller writes to a temporary place
//! and publishes it only on `Ok`.

use std::fmt;
use std::io::{self, Write};

use sha2::{Digest, Sha256};

use crate::encoding::DecodeError;
use crate::ids::{ManifestId, ObjectId};
use crate::manifest::{self, ChunkLayout, ChunkRef, FileManifest};
use crate::object::{OpenError, Repository};
use crate::references::{self, ContentReferences};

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
    let mut restored = Restored {
        digest: Sha256::new(),
        bytes: 0,
        output,
    };
    let leaf = |chunk: &ChunkRef| (chunk.id.into(), references::chunk_digest(chunk.id));
    let mut children = Vec::new();
    match &manifest.layout {
        ChunkLayout::Inline(chunks) => {
            for chunk in chunks {
                restored.append(repository, source, chunk)?;
                children.push(leaf(chunk));
            }
        }
        ChunkLayout::ChunkLists(lists) => {
            for list in lists {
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
                let before = restored.bytes;
                for chunk in &chunks {
                    restored.append(repository, source, chunk)?;
                }
                if restored.bytes - before != list.plain_bytes {
                    return Err(RestoreError::Inconsistent(Inconsistency::ChunkListBytes));
                }
                let listed: Vec<_> = chunks.iter().map(leaf).collect();
                children.push((
                    list.id.into(),
                    references::reference_digest(list.id.into(), &listed),
                ));
            }
        }
    }
    if restored.bytes != manifest.size {
        return Err(RestoreError::Inconsistent(Inconsistency::FileSize));
    }
    if <[u8; 32]>::from(restored.digest.finalize()) != manifest.content_sha256 {
        return Err(RestoreError::Inconsistent(Inconsistency::ContentDigest));
    }
    Ok(ContentReferences(children))
}

struct Restored<'a, W: Write> {
    digest: Sha256,
    bytes: u64,
    output: &'a mut W,
}

impl<W: Write> Restored<'_, W> {
    fn append<S: ObjectSource>(
        &mut self,
        repository: &Repository,
        source: &mut S,
        chunk: &ChunkRef,
    ) -> Result<(), RestoreError<S::Error>> {
        let plaintext = fetch_and_open(repository, source, chunk.id.into())?;
        if plaintext.len() != chunk.plain_len as usize {
            return Err(RestoreError::Inconsistent(Inconsistency::ChunkLength));
        }
        self.digest.update(&plaintext);
        self.bytes += plaintext.len() as u64;
        self.output
            .write_all(&plaintext)
            .map_err(RestoreError::Write)
    }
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
