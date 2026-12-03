// SPDX-License-Identifier: AGPL-3.0-or-later
//! File manifests and chunk lists (ADR 0007, section 7).
//!
//! A manifest describes one version of one file: where it belongs, its
//! metadata and the chunks that make up its content. Both directions
//! validate: a manifest that breaks a rule is neither written nor accepted,
//! so a restore never has to wonder what a strange one means.

use std::fmt;

use crate::encoding::{DecodeError, Reader, Writer};
use crate::ids::{ChunkId, ChunkListId, FileId, RootId};
use crate::object::MAX_CHUNK_LEN;

const MANIFEST_DOMAIN: &str = "bakkit/v1/file-manifest";
const CHUNK_LIST_DOMAIN: &str = "bakkit/v1/chunk-list";

pub const MAX_PATH_LEN: usize = 4096;
pub const MAX_SYMLINK_TARGET_LEN: usize = 4096;
/// A file with more chunks than this keeps its references in chunk lists.
pub const MAX_INLINE_CHUNKS: usize = 4096;
pub const MAX_CHUNK_LISTS: usize = 65536;
pub const MAX_CHUNKS_PER_LIST: usize = 65536;

const KIND_FILE: u8 = 1;
const KIND_SYMLINK: u8 = 2;
const LAYOUT_INLINE: u8 = 0;
const LAYOUT_CHUNK_LISTS: u8 = 1;

/// SHA-256 of no bytes: the content digest of an empty file and of a symlink.
pub(crate) const SHA256_OF_NOTHING: [u8; 32] = [
    0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9, 0x24,
    0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b, 0x78, 0x52, 0xb8, 0x55,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkRef {
    pub id: ChunkId,
    pub plain_len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkListRef {
    pub id: ChunkListId,
    pub chunk_count: u32,
    pub plain_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileKind {
    File,
    /// The link's target as stored in the filesystem; never followed.
    Symlink {
        target: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkLayout {
    Inline(Vec<ChunkRef>),
    ChunkLists(Vec<ChunkListRef>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileManifest {
    pub root_id: RootId,
    pub file_id: FileId,
    pub kind: FileKind,
    /// Relative to the root, `/` separated; see [`validate_relative_path`].
    pub relative_path: String,
    pub mode: u32,
    pub mtime_ns: i64,
    pub size: u64,
    pub content_sha256: [u8; 32],
    pub layout: ChunkLayout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathError {
    Empty,
    TooLong,
    Absolute,
    EmptyComponent,
    DotComponent,
    Nul,
}

/// The rule a manifest broke. Each names one check so a test can tell them
/// apart; none carries file names or content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    Path(PathError),
    SymlinkTarget,
    SymlinkWithContent,
    TooManyChunks,
    TooManyChunkLists,
    EmptyChunkList,
    ChunkLength,
    /// The chunk lengths do not add up to the declared size.
    SizeMismatch,
}

/// A path that is safe to join below a restore directory: relative, no
/// empty, `.` or `..` component, no NUL. Checked when a manifest is built
/// and again when one is read, because a manifest is input like any other.
pub fn validate_relative_path(path: &str) -> Result<(), PathError> {
    if path.is_empty() {
        return Err(PathError::Empty);
    }
    if path.len() > MAX_PATH_LEN {
        return Err(PathError::TooLong);
    }
    if path.starts_with('/') {
        return Err(PathError::Absolute);
    }
    if path.contains('\0') {
        return Err(PathError::Nul);
    }
    for component in path.split('/') {
        match component {
            "" => return Err(PathError::EmptyComponent),
            "." | ".." => return Err(PathError::DotComponent),
            _ => {}
        }
    }
    Ok(())
}

impl FileManifest {
    pub fn validate(&self) -> Result<(), ManifestError> {
        validate_relative_path(&self.relative_path).map_err(ManifestError::Path)?;
        let content_bytes = match &self.layout {
            ChunkLayout::Inline(chunks) => {
                if chunks.len() > MAX_INLINE_CHUNKS {
                    return Err(ManifestError::TooManyChunks);
                }
                total_plain_len(chunks)?
            }
            ChunkLayout::ChunkLists(lists) => {
                if lists.len() > MAX_CHUNK_LISTS {
                    return Err(ManifestError::TooManyChunkLists);
                }
                let mut total: u64 = 0;
                for list in lists {
                    let count = list.chunk_count as usize;
                    if count == 0 {
                        return Err(ManifestError::EmptyChunkList);
                    }
                    if count > MAX_CHUNKS_PER_LIST {
                        return Err(ManifestError::TooManyChunks);
                    }
                    // Between one byte per chunk and a full chunk per chunk.
                    if list.plain_bytes < u64::from(list.chunk_count)
                        || list.plain_bytes > u64::from(list.chunk_count) * MAX_CHUNK_LEN as u64
                    {
                        return Err(ManifestError::ChunkLength);
                    }
                    total = total
                        .checked_add(list.plain_bytes)
                        .ok_or(ManifestError::SizeMismatch)?;
                }
                total
            }
        };
        if content_bytes != self.size {
            return Err(ManifestError::SizeMismatch);
        }
        if let FileKind::Symlink { target } = &self.kind {
            if target.is_empty() || target.len() > MAX_SYMLINK_TARGET_LEN || target.contains(&0) {
                return Err(ManifestError::SymlinkTarget);
            }
            if self.size != 0 || self.content_sha256 != SHA256_OF_NOTHING {
                return Err(ManifestError::SymlinkWithContent);
            }
        }
        Ok(())
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>, ManifestError> {
        self.validate()?;
        let (kind, symlink_target): (u8, &[u8]) = match &self.kind {
            FileKind::File => (KIND_FILE, &[]),
            FileKind::Symlink { target } => (KIND_SYMLINK, target),
        };
        let mut writer = Writer::new(MANIFEST_DOMAIN)
            .fixed(self.root_id.as_bytes())
            .fixed(self.file_id.as_bytes())
            .u8(kind)
            .bytes(self.relative_path.as_bytes())
            .u32(self.mode)
            .i64(self.mtime_ns)
            .u64(self.size)
            .fixed(&self.content_sha256)
            .bytes(symlink_target);
        match &self.layout {
            ChunkLayout::Inline(chunks) => {
                writer = write_chunk_refs(writer.u8(LAYOUT_INLINE), chunks);
            }
            ChunkLayout::ChunkLists(lists) => {
                writer = writer.u8(LAYOUT_CHUNK_LISTS).count(lists.len());
                for list in lists {
                    writer = writer
                        .fixed(list.id.as_bytes())
                        .u32(list.chunk_count)
                        .u64(list.plain_bytes);
                }
            }
        }
        Ok(writer.finish())
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes, MANIFEST_DOMAIN)?;
        let root_id = RootId::from_bytes(reader.fixed()?);
        let file_id = FileId::from_bytes(reader.fixed()?);
        let kind = reader.u8()?;
        let relative_path = reader.string(MAX_PATH_LEN)?.to_owned();
        let mode = reader.u32()?;
        let mtime_ns = reader.i64()?;
        let size = reader.u64()?;
        let content_sha256 = reader.fixed()?;
        let symlink_target = reader.bytes(MAX_SYMLINK_TARGET_LEN)?;
        let kind = match kind {
            KIND_FILE if symlink_target.is_empty() => FileKind::File,
            KIND_FILE => return Err(DecodeError::Invalid("symlink target on a regular file")),
            KIND_SYMLINK => FileKind::Symlink {
                target: symlink_target.to_vec(),
            },
            _ => return Err(DecodeError::Invalid("file kind")),
        };
        let layout = match reader.u8()? {
            LAYOUT_INLINE => ChunkLayout::Inline(read_chunk_refs(&mut reader, MAX_INLINE_CHUNKS)?),
            LAYOUT_CHUNK_LISTS => {
                let count = reader.count(MAX_CHUNK_LISTS)?;
                let mut lists = Vec::with_capacity(count);
                for _ in 0..count {
                    lists.push(ChunkListRef {
                        id: ChunkListId::from_bytes(reader.fixed()?),
                        chunk_count: reader.u32()?,
                        plain_bytes: reader.u64()?,
                    });
                }
                ChunkLayout::ChunkLists(lists)
            }
            _ => return Err(DecodeError::Invalid("chunk layout")),
        };
        reader.finish()?;
        let manifest = Self {
            root_id,
            file_id,
            kind,
            relative_path,
            mode,
            mtime_ns,
            size,
            content_sha256,
            layout,
        };
        manifest
            .validate()
            .map_err(|error| DecodeError::Invalid(error.what()))?;
        Ok(manifest)
    }
}

/// A chunk list: 1 to [`MAX_CHUNKS_PER_LIST`] references.
pub(crate) fn encode_chunk_list(chunks: &[ChunkRef]) -> Result<Vec<u8>, ManifestError> {
    validate_chunk_list(chunks)?;
    Ok(write_chunk_refs(Writer::new(CHUNK_LIST_DOMAIN), chunks).finish())
}

pub(crate) fn decode_chunk_list(bytes: &[u8]) -> Result<Vec<ChunkRef>, DecodeError> {
    let mut reader = Reader::new(bytes, CHUNK_LIST_DOMAIN)?;
    let chunks = read_chunk_refs(&mut reader, MAX_CHUNKS_PER_LIST)?;
    reader.finish()?;
    validate_chunk_list(&chunks).map_err(|error| DecodeError::Invalid(error.what()))?;
    Ok(chunks)
}

fn validate_chunk_list(chunks: &[ChunkRef]) -> Result<(), ManifestError> {
    if chunks.is_empty() {
        return Err(ManifestError::EmptyChunkList);
    }
    if chunks.len() > MAX_CHUNKS_PER_LIST {
        return Err(ManifestError::TooManyChunks);
    }
    total_plain_len(chunks).map(drop)
}

/// Sum of the chunk lengths; every chunk holds 1 to [`MAX_CHUNK_LEN`] bytes.
pub(crate) fn total_plain_len(chunks: &[ChunkRef]) -> Result<u64, ManifestError> {
    let mut total: u64 = 0;
    for chunk in chunks {
        if chunk.plain_len == 0 || chunk.plain_len as usize > MAX_CHUNK_LEN {
            return Err(ManifestError::ChunkLength);
        }
        total += u64::from(chunk.plain_len); // at most 65536 chunks of 4 MiB: no overflow
    }
    Ok(total)
}

fn write_chunk_refs(mut writer: Writer, chunks: &[ChunkRef]) -> Writer {
    writer = writer.count(chunks.len());
    for chunk in chunks {
        writer = writer.fixed(chunk.id.as_bytes()).u32(chunk.plain_len);
    }
    writer
}

fn read_chunk_refs(reader: &mut Reader<'_>, limit: usize) -> Result<Vec<ChunkRef>, DecodeError> {
    let count = reader.count(limit)?;
    let mut chunks = Vec::with_capacity(count);
    for _ in 0..count {
        chunks.push(ChunkRef {
            id: ChunkId::from_bytes(reader.fixed()?),
            plain_len: reader.u32()?,
        });
    }
    Ok(chunks)
}

impl ManifestError {
    fn what(self) -> &'static str {
        match self {
            Self::Path(PathError::Empty) => "path: empty",
            Self::Path(PathError::TooLong) => "path: too long",
            Self::Path(PathError::Absolute) => "path: absolute",
            Self::Path(PathError::EmptyComponent) => "path: empty component",
            Self::Path(PathError::DotComponent) => "path: . or .. component",
            Self::Path(PathError::Nul) => "path: NUL byte",
            Self::SymlinkTarget => "symlink target",
            Self::SymlinkWithContent => "symlink with content",
            Self::TooManyChunks => "chunk count",
            Self::TooManyChunkLists => "chunk list count",
            Self::EmptyChunkList => "empty chunk list",
            Self::ChunkLength => "chunk length",
            Self::SizeMismatch => "size that differs from the chunk lengths",
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid manifest: {}", self.what())
    }
}

impl std::error::Error for ManifestError {}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub(crate) fn chunk_ref(fill: u8, plain_len: u32) -> ChunkRef {
        ChunkRef {
            id: ChunkId::from_bytes([fill; 32]),
            plain_len,
        }
    }

    pub(crate) fn file_manifest(chunks: Vec<ChunkRef>) -> FileManifest {
        FileManifest {
            root_id: RootId::from_bytes([0x11; 16]),
            file_id: FileId::from_bytes([0x22; 16]),
            kind: FileKind::File,
            relative_path: "docs/report.txt".into(),
            mode: 0o100644,
            mtime_ns: 1_800_000_000_123_456_789,
            size: chunks.iter().map(|chunk| u64::from(chunk.plain_len)).sum(),
            content_sha256: [0x33; 32],
            layout: ChunkLayout::Inline(chunks),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::testing::*;
    use super::*;

    fn symlink_manifest() -> FileManifest {
        FileManifest {
            kind: FileKind::Symlink {
                target: b"../shared/target".to_vec(),
            },
            content_sha256: SHA256_OF_NOTHING,
            ..file_manifest(Vec::new())
        }
    }

    fn list_manifest() -> FileManifest {
        let lists = vec![
            ChunkListRef {
                id: ChunkListId::from_bytes([0x44; 16]),
                chunk_count: 3,
                plain_bytes: 3_000_000,
            },
            ChunkListRef {
                id: ChunkListId::from_bytes([0x55; 16]),
                chunk_count: 1,
                plain_bytes: 17,
            },
        ];
        FileManifest {
            size: 3_000_017,
            layout: ChunkLayout::ChunkLists(lists),
            ..file_manifest(Vec::new())
        }
    }

    #[test]
    fn manifests_of_every_kind_round_trip() {
        let manifests = [
            file_manifest(Vec::new()),
            file_manifest(vec![chunk_ref(1, 1), chunk_ref(2, MAX_CHUNK_LEN as u32)]),
            list_manifest(),
            symlink_manifest(),
            FileManifest {
                mtime_ns: -1,
                mode: u32::MAX,
                relative_path: "ž/日本語/ a b ".into(),
                ..file_manifest(Vec::new())
            },
        ];
        for manifest in manifests {
            let encoded = manifest.encode().unwrap();
            assert_eq!(FileManifest::decode(&encoded).unwrap(), manifest);
        }
    }

    #[test]
    fn manifest_encoding_is_the_documented_byte_layout() {
        let manifest = FileManifest {
            relative_path: "a/b".into(),
            ..file_manifest(vec![chunk_ref(0xcc, 258)])
        };
        let mut expected = b"bakkit/v1/file-manifest\0".to_vec();
        expected.extend_from_slice(&[0x11; 16]); // root_id
        expected.extend_from_slice(&[0x22; 16]); // file_id
        expected.push(1); // kind: file
        expected.extend_from_slice(&[0, 0, 0, 3]);
        expected.extend_from_slice(b"a/b");
        expected.extend_from_slice(&0o100644u32.to_be_bytes());
        expected.extend_from_slice(&1_800_000_000_123_456_789i64.to_be_bytes());
        expected.extend_from_slice(&258u64.to_be_bytes());
        expected.extend_from_slice(&[0x33; 32]); // content_sha256
        expected.extend_from_slice(&[0, 0, 0, 0]); // no symlink target
        expected.push(0); // layout: inline
        expected.extend_from_slice(&[0, 0, 0, 1]);
        expected.extend_from_slice(&[0xcc; 32]);
        expected.extend_from_slice(&[0, 0, 1, 2]);
        assert_eq!(manifest.encode().unwrap(), expected);
    }

    #[test]
    fn chunk_lists_round_trip_and_have_the_documented_layout() {
        let chunks = vec![chunk_ref(7, 5), chunk_ref(8, 6)];
        let encoded = encode_chunk_list(&chunks).unwrap();
        let mut expected = b"bakkit/v1/chunk-list\0".to_vec();
        expected.extend_from_slice(&[0, 0, 0, 2]);
        expected.extend_from_slice(&[7; 32]);
        expected.extend_from_slice(&[0, 0, 0, 5]);
        expected.extend_from_slice(&[8; 32]);
        expected.extend_from_slice(&[0, 0, 0, 6]);
        assert_eq!(encoded, expected);
        assert_eq!(decode_chunk_list(&encoded).unwrap(), chunks);

        assert_eq!(encode_chunk_list(&[]), Err(ManifestError::EmptyChunkList));
        assert_eq!(
            decode_chunk_list(b"bakkit/v1/chunk-list\0\0\0\0\0"),
            Err(DecodeError::Invalid("empty chunk list"))
        );
        assert_eq!(
            encode_chunk_list(&[chunk_ref(1, 0)]),
            Err(ManifestError::ChunkLength)
        );
        assert_eq!(
            encode_chunk_list(&vec![chunk_ref(1, 1); MAX_CHUNKS_PER_LIST + 1]),
            Err(ManifestError::TooManyChunks)
        );
        // A manifest is not a chunk list and the other way round.
        assert_eq!(
            decode_chunk_list(&file_manifest(Vec::new()).encode().unwrap()),
            Err(DecodeError::WrongDomain)
        );
        assert_eq!(
            FileManifest::decode(&encoded),
            Err(DecodeError::WrongDomain)
        );
    }

    #[test]
    fn unsafe_paths_are_refused() {
        for (path, error) in [
            ("", PathError::Empty),
            ("/etc/passwd", PathError::Absolute),
            ("a//b", PathError::EmptyComponent),
            ("a/", PathError::EmptyComponent),
            ("..", PathError::DotComponent),
            ("a/../b", PathError::DotComponent),
            ("a/./b", PathError::DotComponent),
            ("a/b/..", PathError::DotComponent),
            ("a\0b", PathError::Nul),
        ] {
            assert_eq!(validate_relative_path(path), Err(error), "{path:?}");
            let manifest = FileManifest {
                relative_path: path.into(),
                ..file_manifest(Vec::new())
            };
            assert_eq!(
                manifest.encode(),
                Err(ManifestError::Path(error)),
                "{path:?}"
            );
        }
        assert_eq!(
            validate_relative_path(&"a".repeat(MAX_PATH_LEN + 1)),
            Err(PathError::TooLong)
        );
        for path in [
            "a",
            "a/b",
            "...",
            "..a",
            "a..",
            ".hidden",
            "a b/c\\d",
            &"a".repeat(MAX_PATH_LEN),
        ] {
            assert_eq!(validate_relative_path(path), Ok(()), "{path:?}");
        }
    }

    /// A manifest that was written by a key holder is still input: an unsafe
    /// path in authenticated bytes is refused on decode as well.
    #[test]
    fn a_decoded_manifest_with_an_unsafe_path_is_refused() {
        let encoded = FileManifest {
            relative_path: "aa/bb".into(),
            ..file_manifest(Vec::new())
        }
        .encode()
        .unwrap();
        let position = encoded
            .windows(5)
            .position(|window| window == b"aa/bb")
            .unwrap();
        let mut altered = encoded.clone();
        altered[position..position + 5].copy_from_slice(b"../bb");
        assert_eq!(
            FileManifest::decode(&altered),
            Err(DecodeError::Invalid("path: . or .. component"))
        );
        altered[position..position + 5].copy_from_slice(b"/a/bb");
        assert_eq!(
            FileManifest::decode(&altered),
            Err(DecodeError::Invalid("path: absolute"))
        );
        altered[position..position + 5].copy_from_slice(b"a\xff/bb");
        assert_eq!(
            FileManifest::decode(&altered),
            Err(DecodeError::InvalidUtf8)
        );
    }

    #[test]
    fn inconsistent_manifests_are_refused_in_both_directions() {
        let cases: Vec<(FileManifest, ManifestError)> = vec![
            (
                FileManifest {
                    size: 6,
                    ..file_manifest(vec![chunk_ref(1, 5)])
                },
                ManifestError::SizeMismatch,
            ),
            (
                FileManifest {
                    size: 0,
                    ..file_manifest(vec![chunk_ref(1, 0)])
                },
                ManifestError::ChunkLength,
            ),
            (
                file_manifest(vec![chunk_ref(1, MAX_CHUNK_LEN as u32 + 1)]),
                ManifestError::ChunkLength,
            ),
            (
                file_manifest(vec![chunk_ref(1, 1); MAX_INLINE_CHUNKS + 1]),
                ManifestError::TooManyChunks,
            ),
            (
                FileManifest {
                    kind: FileKind::Symlink { target: Vec::new() },
                    ..symlink_manifest()
                },
                ManifestError::SymlinkTarget,
            ),
            (
                FileManifest {
                    kind: FileKind::Symlink {
                        target: b"a\0b".to_vec(),
                    },
                    ..symlink_manifest()
                },
                ManifestError::SymlinkTarget,
            ),
            (
                FileManifest {
                    kind: FileKind::Symlink {
                        target: vec![b'a'; MAX_SYMLINK_TARGET_LEN + 1],
                    },
                    ..symlink_manifest()
                },
                ManifestError::SymlinkTarget,
            ),
            (
                FileManifest {
                    size: 1,
                    layout: ChunkLayout::Inline(vec![chunk_ref(1, 1)]),
                    ..symlink_manifest()
                },
                ManifestError::SymlinkWithContent,
            ),
            (
                FileManifest {
                    content_sha256: [0; 32],
                    ..symlink_manifest()
                },
                ManifestError::SymlinkWithContent,
            ),
            (
                FileManifest {
                    layout: ChunkLayout::ChunkLists(vec![ChunkListRef {
                        id: ChunkListId::from_bytes([1; 16]),
                        chunk_count: 0,
                        plain_bytes: 0,
                    }]),
                    ..file_manifest(Vec::new())
                },
                ManifestError::EmptyChunkList,
            ),
            (
                FileManifest {
                    size: 1,
                    layout: ChunkLayout::ChunkLists(vec![ChunkListRef {
                        id: ChunkListId::from_bytes([1; 16]),
                        chunk_count: 2,
                        plain_bytes: 1,
                    }]),
                    ..file_manifest(Vec::new())
                },
                ManifestError::ChunkLength,
            ),
            (
                FileManifest {
                    size: 2 * MAX_CHUNK_LEN as u64 + 1,
                    layout: ChunkLayout::ChunkLists(vec![ChunkListRef {
                        id: ChunkListId::from_bytes([1; 16]),
                        chunk_count: 2,
                        plain_bytes: 2 * MAX_CHUNK_LEN as u64 + 1,
                    }]),
                    ..file_manifest(Vec::new())
                },
                ManifestError::ChunkLength,
            ),
            (
                FileManifest {
                    size: 70_000,
                    layout: ChunkLayout::ChunkLists(vec![ChunkListRef {
                        id: ChunkListId::from_bytes([1; 16]),
                        chunk_count: MAX_CHUNKS_PER_LIST as u32 + 1,
                        plain_bytes: 70_000,
                    }]),
                    ..file_manifest(Vec::new())
                },
                ManifestError::TooManyChunks,
            ),
            (
                FileManifest {
                    size: 1,
                    ..list_manifest()
                },
                ManifestError::SizeMismatch,
            ),
        ];
        for (manifest, error) in cases {
            assert_eq!(manifest.validate(), Err(error));
            assert_eq!(manifest.encode(), Err(error));
        }
    }

    /// Decode applies the same rules: each of these is a well-formed
    /// encoding of a manifest that breaks one.
    #[test]
    fn well_formed_encodings_of_invalid_manifests_are_refused() {
        let valid = file_manifest(vec![chunk_ref(1, 5)]).encode().unwrap();
        let size_position = valid.len() - (32 + 4 + 4 + 1 + 4 + 32 + 8);
        assert_eq!(valid[size_position..size_position + 8], 5u64.to_be_bytes());

        let mut wrong_size = valid.clone();
        wrong_size[size_position + 7] = 6;
        assert_eq!(
            FileManifest::decode(&wrong_size),
            Err(DecodeError::Invalid(
                "size that differs from the chunk lengths"
            ))
        );

        let kind_position = b"bakkit/v1/file-manifest\0".len() + 32;
        for (kind, error) in [(0, "file kind"), (3, "file kind"), (2, "symlink target")] {
            let mut altered = valid.clone();
            altered[kind_position] = kind;
            assert_eq!(
                FileManifest::decode(&altered),
                Err(DecodeError::Invalid(error)),
                "kind {kind}"
            );
        }

        let layout_position = valid.len() - (1 + 4 + 36);
        let mut unknown_layout = valid.clone();
        unknown_layout[layout_position] = 2;
        assert_eq!(
            FileManifest::decode(&unknown_layout),
            Err(DecodeError::Invalid("chunk layout"))
        );

        let mut file_with_target = file_manifest(Vec::new()).encode().unwrap();
        let target_length = file_with_target.len() - (1 + 4 + 1);
        file_with_target[target_length] = 1;
        file_with_target.insert(target_length + 1, b'x');
        assert_eq!(
            FileManifest::decode(&file_with_target),
            Err(DecodeError::Invalid("symlink target on a regular file"))
        );
    }

    #[test]
    fn truncated_and_extended_encodings_are_refused() {
        for manifest in [
            file_manifest(vec![chunk_ref(1, 5), chunk_ref(2, 6)]),
            list_manifest(),
            symlink_manifest(),
        ] {
            let encoded = manifest.encode().unwrap();
            for kept in 0..encoded.len() {
                assert!(
                    FileManifest::decode(&encoded[..kept]).is_err(),
                    "{kept} of {} bytes",
                    encoded.len()
                );
            }
            let mut extended = encoded.clone();
            extended.push(0);
            assert_eq!(
                FileManifest::decode(&extended),
                Err(DecodeError::TrailingBytes)
            );
        }
    }

    /// A count far above the limit is refused by the limit, before anything
    /// is allocated for the elements it announces.
    #[test]
    fn huge_declared_counts_are_refused_by_their_limits() {
        let mut encoded = file_manifest(Vec::new()).encode().unwrap();
        let count_position = encoded.len() - 4;
        encoded[count_position..].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(
            FileManifest::decode(&encoded),
            Err(DecodeError::OverLimit {
                limit: MAX_INLINE_CHUNKS,
                found: u64::from(u32::MAX)
            })
        );

        let mut list = b"bakkit/v1/chunk-list\0".to_vec();
        list.extend_from_slice(&(MAX_CHUNKS_PER_LIST as u32 + 1).to_be_bytes());
        assert_eq!(
            decode_chunk_list(&list),
            Err(DecodeError::OverLimit {
                limit: MAX_CHUNKS_PER_LIST,
                found: MAX_CHUNKS_PER_LIST as u64 + 1
            })
        );
    }

    fn arbitrary_manifest() -> impl Strategy<Value = FileManifest> {
        let chunks =
            proptest::collection::vec((any::<[u8; 32]>(), 1..=MAX_CHUNK_LEN as u32), 0..20);
        let path = proptest::collection::vec("[a-zA-Z0-9 _.ž-]{1,12}", 1..5)
            .prop_map(|parts| parts.join("/"))
            .prop_filter("valid path", |path| validate_relative_path(path).is_ok());
        (
            chunks,
            path,
            any::<u32>(),
            any::<i64>(),
            any::<[u8; 32]>(),
            any::<[u8; 16]>(),
        )
            .prop_map(
                |(chunks, relative_path, mode, mtime_ns, content_sha256, file_id)| FileManifest {
                    relative_path,
                    mode,
                    mtime_ns,
                    content_sha256,
                    file_id: FileId::from_bytes(file_id),
                    ..file_manifest(
                        chunks
                            .into_iter()
                            .map(|(id, plain_len)| ChunkRef {
                                id: ChunkId::from_bytes(id),
                                plain_len,
                            })
                            .collect(),
                    )
                },
            )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn any_valid_manifest_round_trips(manifest in arbitrary_manifest()) {
            let encoded = manifest.encode().unwrap();
            prop_assert_eq!(FileManifest::decode(&encoded).unwrap(), manifest);
        }

        /// Parser fuzzing: arbitrary bytes after the right domain tag never
        /// panic, and whatever decodes is valid and has exactly one encoding.
        #[test]
        fn whatever_decodes_is_valid_and_canonical(tail in proptest::collection::vec(any::<u8>(), 0..400)) {
            let mut bytes = b"bakkit/v1/file-manifest\0".to_vec();
            bytes.extend_from_slice(&tail);
            if let Ok(manifest) = FileManifest::decode(&bytes) {
                prop_assert_eq!(manifest.validate(), Ok(()));
                prop_assert_eq!(manifest.encode().unwrap(), bytes);
            }
        }

        /// Parser fuzzing: a valid manifest with some bytes changed either is
        /// refused or decodes to a valid manifest that encodes to those bytes.
        #[test]
        fn a_mutated_manifest_is_refused_or_canonical(
            manifest in arbitrary_manifest(),
            changes in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4),
        ) {
            let mut bytes = manifest.encode().unwrap();
            for (position, value) in changes {
                let position = position.index(bytes.len());
                bytes[position] = value;
            }
            if let Ok(decoded) = FileManifest::decode(&bytes) {
                prop_assert_eq!(decoded.validate(), Ok(()));
                prop_assert_eq!(decoded.encode().unwrap(), bytes);
            }
        }

        #[test]
        fn arbitrary_chunk_list_bytes_never_panic(tail in proptest::collection::vec(any::<u8>(), 0..200)) {
            let mut bytes = b"bakkit/v1/chunk-list\0".to_vec();
            bytes.extend_from_slice(&tail);
            if let Ok(chunks) = decode_chunk_list(&bytes) {
                prop_assert_eq!(encode_chunk_list(&chunks).unwrap(), bytes);
            }
        }
    }
}
