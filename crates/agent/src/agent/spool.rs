// SPDX-License-Identifier: AGPL-3.0-or-later
//! The offline spool (ADR 0011, section 9): versions captured while the
//! server could not be reached, as the sealed objects an upload would have
//! sent.
//!
//! The files here are ciphertext under the repository's keys and carry no
//! name of a user's file. Which version they make is in the database. The
//! spool has a budget: a capture that does not fit is not made, and the
//! caller counts it as missed.
//!
//! A spool file ends with a hash of its bytes. An object that reached the
//! server damaged would be committed and fail only at restore, so one that
//! does not match is not sent.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use bakkit_core::{
    BackupError, FileEntry, FileManifest, ManifestId, ObjectId, ObjectSink, OsRandom, Repository,
    SealedObject, back_up_file, back_up_symlink,
};
use sha2::{Digest, Sha256};

use crate::activity::Activity;
use crate::tree_listing::{Found, FoundKind};

const MAGIC: &[u8; 4] = b"BKS1";
const HASH_LEN: usize = 32;

pub(crate) struct Spool {
    directory: PathBuf,
}

/// One version in the spool: its manifest and its objects, children first.
pub(crate) struct Captured {
    pub(crate) manifest_id: ManifestId,
    pub(crate) manifest: FileManifest,
    pub(crate) objects: Vec<(ObjectId, u64)>,
}

#[derive(Debug)]
pub(crate) enum SpoolError {
    /// The capture would take the spool over its budget.
    Full,
    Io(io::Error),
}

impl std::fmt::Display for SpoolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full => f.write_str("the offline spool is full"),
            Self::Io(error) => write!(f, "the offline spool: {error}"),
        }
    }
}

impl Spool {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// Seals the file or link as it is on disk into the spool. `room` is
    /// what the budget leaves. On an error nothing of the capture stays.
    pub(crate) fn capture(
        &self,
        repository: &Repository,
        entry: FileEntry,
        found: &Found,
        room: u64,
        activity: &Activity,
    ) -> Result<Captured, BackupError<SpoolError>> {
        let mut sink = CaptureSink {
            spool: self,
            room,
            written: Vec::new(),
            objects: Vec::new(),
        };
        let stored = match &found.kind {
            FoundKind::File { size } => File::open(&found.path)
                .map_err(BackupError::Read)
                .and_then(|content| {
                    let content =
                        activity.reading(content, found.path.display().to_string(), *size);
                    back_up_file(repository, entry, content, &mut OsRandom, &mut sink)
                }),
            FoundKind::Symlink { target } => {
                back_up_symlink(repository, entry, target, &mut OsRandom, &mut sink)
            }
        };
        match stored {
            Ok((manifest_id, manifest)) => Ok(Captured {
                manifest_id,
                manifest,
                objects: sink.objects,
            }),
            Err(error) => {
                sink.discard();
                Err(error)
            }
        }
    }

    /// Reads an object back. `None`: the file is missing or is not what
    /// was written.
    pub(crate) fn load(&self, object_type: u8, id: &[u8]) -> Option<SealedObject> {
        let expected = ObjectId::from_parts(object_type, id)?;
        let mut bytes = Vec::new();
        File::open(self.path_of(&expected))
            .and_then(|mut file| file.read_to_end(&mut bytes))
            .ok()?;
        let object = decode(&bytes)?;
        (object.id == expected).then_some(object)
    }

    pub(crate) fn remove(&self, objects: &[(u8, Vec<u8>)]) {
        for (object_type, id) in objects {
            if let Some(id) = ObjectId::from_parts(*object_type, id) {
                let _ = fs::remove_file(self.path_of(&id));
            }
        }
    }

    /// Removes the files of `objects` that `keep` does not want: what a
    /// capture wrote before it turned out that it will not be recorded.
    pub(crate) fn discard(&self, objects: &[(ObjectId, u64)], keep: impl Fn(&ObjectId) -> bool) {
        for (id, _) in objects {
            if !keep(id) {
                let _ = fs::remove_file(self.path_of(id));
            }
        }
    }

    /// Removes every file `known` does not name: what a capture left that
    /// was interrupted before it was recorded.
    pub(crate) fn sweep(&self, known: impl Fn(&Path) -> bool) -> io::Result<()> {
        for entry in fs::read_dir(&self.directory)? {
            let path = entry?.path();
            if !known(&path) {
                let _ = fs::remove_file(&path);
            }
        }
        Ok(())
    }

    pub(crate) fn path_of(&self, id: &ObjectId) -> PathBuf {
        let name: String = id
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.directory
            .join(format!("{}-{name}", id.object_type() as u8))
    }
}

struct CaptureSink<'a> {
    spool: &'a Spool,
    room: u64,
    /// Files this capture created: removed if it fails.
    written: Vec<PathBuf>,
    objects: Vec<(ObjectId, u64)>,
}

impl CaptureSink<'_> {
    fn discard(&self) {
        for path in &self.written {
            let _ = fs::remove_file(path);
        }
    }
}

impl ObjectSink for CaptureSink<'_> {
    type Error = SpoolError;

    fn put(&mut self, object: SealedObject) -> Result<(), SpoolError> {
        let path = self.spool.path_of(&object.id);
        let bytes = encode(&object);
        let size = bytes.len() as u64;
        // An earlier capture, or an earlier chunk of this file, holds it.
        if path.exists() {
            self.objects.push((object.id, size));
            return Ok(());
        }
        if size > self.room {
            return Err(SpoolError::Full);
        }
        // Under its final name only when complete: a file found there is
        // taken for the object.
        let temporary = path.with_extension("part");
        let written = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut file| {
                file.write_all(&bytes)?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temporary, &path));
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(SpoolError::Io(error));
        }
        self.room -= size;
        self.written.push(path);
        self.objects.push((object.id, size));
        Ok(())
    }
}

fn encode(object: &SealedObject) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(object.blob.len() + 128 + object.references.len() * 33);
    bytes.extend_from_slice(MAGIC);
    put_id(&mut bytes, &object.id);
    bytes.extend_from_slice(&(object.references.len() as u32).to_be_bytes());
    for reference in &object.references {
        put_id(&mut bytes, reference);
    }
    bytes.extend_from_slice(&object.reference_digest);
    bytes.extend_from_slice(&(object.blob.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&object.blob);
    let hash = Sha256::digest(&bytes);
    bytes.extend_from_slice(&hash);
    bytes
}

fn put_id(bytes: &mut Vec<u8>, id: &ObjectId) {
    bytes.push(id.object_type() as u8);
    bytes.push(id.as_bytes().len() as u8);
    bytes.extend_from_slice(id.as_bytes());
}

fn decode(bytes: &[u8]) -> Option<SealedObject> {
    let (content, hash) = bytes.split_at_checked(bytes.len().checked_sub(HASH_LEN)?)?;
    if Sha256::digest(content).as_slice() != hash {
        return None;
    }
    let mut rest = content.strip_prefix(MAGIC)?;
    let id = take_id(&mut rest)?;
    let count = u32::from_be_bytes(take(&mut rest, 4)?.try_into().ok()?);
    let mut references = Vec::new();
    for _ in 0..count {
        references.push(take_id(&mut rest)?);
    }
    let reference_digest = take(&mut rest, 32)?.try_into().ok()?;
    let length = u32::from_be_bytes(take(&mut rest, 4)?.try_into().ok()?) as usize;
    let blob = take(&mut rest, length)?.to_vec();
    rest.is_empty().then_some(SealedObject {
        id,
        blob,
        references,
        reference_digest,
    })
}

fn take<'a>(rest: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (taken, after) = rest.split_at_checked(length)?;
    *rest = after;
    Some(taken)
}

fn take_id(rest: &mut &[u8]) -> Option<ObjectId> {
    let head = take(rest, 2)?;
    ObjectId::from_parts(head[0], take(rest, head[1] as usize)?)
}

#[cfg(test)]
mod tests {
    use bakkit_core::{ChunkId, ManifestId};

    use super::*;

    fn object() -> SealedObject {
        SealedObject {
            id: ObjectId::Manifest(ManifestId::from_bytes([7; 16])),
            blob: vec![1, 2, 3, 4, 5],
            references: vec![
                ObjectId::Chunk(ChunkId::from_bytes([8; 32])),
                ObjectId::Chunk(ChunkId::from_bytes([9; 32])),
            ],
            reference_digest: [0xdd; 32],
        }
    }

    #[test]
    fn an_object_comes_back_as_it_was_written() {
        assert_eq!(decode(&encode(&object())), Some(object()));
    }

    #[test]
    fn a_file_that_was_altered_or_cut_short_is_no_object() {
        let bytes = encode(&object());
        for index in [0, 5, 30, bytes.len() - 40, bytes.len() - 1] {
            let mut altered = bytes.clone();
            altered[index] ^= 1;
            assert_eq!(decode(&altered), None, "byte {index}");
        }
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        assert_eq!(decode(&[]), None);
    }
}
