// SPDX-License-Identifier: AGPL-3.0-or-later
//! Backup and restore through the whole core, against an in-memory stand-in
//! for the server. The store holds exactly what a server would: opaque IDs
//! and ciphertext.

use std::collections::BTreeMap;
use std::io::{self, Write};

use sha2::{Digest, Sha256};

use crate::backup::{
    BackupError, FileEntry, ObjectSink, SealedObject, back_up_file, back_up_file_with_limits,
    back_up_symlink,
};
use crate::envelope::{EnvelopeBinding, EnvelopeError, KdfParams, open_envelope, seal_envelope};
use crate::ids::{FileId, ManifestId, ObjectId, ObjectType, RootId};
use crate::manifest::{ChunkLayout, ChunkRef, FileKind, FileManifest, ManifestError, PathError};
use crate::object::testing::{ACCOUNT, REPOSITORY, incompressible, repository, secrets};
use crate::object::{MAX_CHUNK_LEN, OpenError, Repository};
use crate::phrase::RecoverySecret;
use crate::random::{OsRandom, RandomSource};
use crate::references::{ReferenceDigest, reference_digest};
use crate::restore::{Inconsistency, ObjectSource, RestoreError, read_manifest, restore_content};
use crate::secrets::RepositorySecrets;

#[derive(Default, Clone)]
struct MemoryStore {
    objects: BTreeMap<(u8, Vec<u8>), Vec<u8>>,
    /// What the writer declared about each object, as a server records it.
    declared: BTreeMap<(u8, Vec<u8>), (Vec<ObjectId>, ReferenceDigest)>,
    puts: usize,
}

fn key(id: ObjectId) -> (u8, Vec<u8>) {
    (id.object_type() as u8, id.as_bytes().to_vec())
}

impl MemoryStore {
    fn blob_mut(&mut self, id: ObjectId) -> &mut Vec<u8> {
        self.objects.get_mut(&key(id)).expect("object is stored")
    }

    fn ids_of(&self, object_type: ObjectType) -> Vec<Vec<u8>> {
        self.objects
            .keys()
            .filter(|(stored, _)| *stored == object_type as u8)
            .map(|(_, id)| id.clone())
            .collect()
    }
}

impl ObjectSink for MemoryStore {
    type Error = String;

    fn put(&mut self, object: SealedObject) -> Result<(), String> {
        let SealedObject {
            id,
            blob,
            references,
            reference_digest,
        } = object;
        self.puts += 1;
        if let Some(existing) = self.objects.get(&key(id)) {
            // Format rule: one ID, one ciphertext.
            assert_eq!(
                existing, &blob,
                "{id:?} was stored again with different bytes"
            );
        }
        // What a server enforces: an object arrives after what it names.
        for reference in &references {
            assert!(
                self.objects.contains_key(&key(*reference)),
                "{id:?} was stored before {reference:?}"
            );
        }
        self.objects.insert(key(id), blob);
        self.declared
            .insert(key(id), (references, reference_digest));
        Ok(())
    }
}

impl ObjectSource for MemoryStore {
    type Error = String;

    fn get(&mut self, id: ObjectId) -> Result<Vec<u8>, String> {
        self.objects
            .get(&key(id))
            .cloned()
            .ok_or_else(|| "no such object".to_owned())
    }
}

fn entry(path: &str) -> FileEntry {
    FileEntry {
        root_id: RootId::from_bytes([0x10; 16]),
        file_id: FileId::from_bytes([0x20; 16]),
        relative_path: path.into(),
        mode: 0o100600,
        mtime_ns: 1_790_000_000_000_000_001,
    }
}

fn back_up(store: &mut MemoryStore, path: &str, content: &[u8]) -> (ManifestId, FileManifest) {
    back_up_file(&repository(), entry(path), content, &mut OsRandom, store).unwrap()
}

fn restore(store: &mut MemoryStore, id: ManifestId) -> Result<Vec<u8>, RestoreError<String>> {
    let repository = repository();
    let manifest = read_manifest(&repository, store, id)?;
    let mut output = Vec::new();
    restore_content(&repository, store, &manifest, &mut output)?;
    Ok(output)
}

/// Text with enough variety that the chunker finds boundaries in it.
fn compressible(length: usize) -> Vec<u8> {
    let mut content = Vec::with_capacity(length + 64);
    let mut line = 0u64;
    while content.len() < length {
        writeln!(
            content,
            "line {line}: {:x}",
            line.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        )
        .unwrap();
        line += 1;
    }
    content.truncate(length);
    content
}

#[test]
fn files_of_every_size_round_trip() {
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0x42],
        b"small text file\n".to_vec(),
        incompressible(crate::chunking::MIN_CHUNK_LEN, 1),
        incompressible(MAX_CHUNK_LEN + 1, 2),
        incompressible(9 * 1024 * 1024 + 7, 3),
        compressible(7 * 1024 * 1024),
        vec![0; 9 * 1024 * 1024],
    ];
    for content in cases {
        let mut store = MemoryStore::default();
        let (id, manifest) = back_up(&mut store, "dir/file.bin", &content);
        assert_eq!(manifest.size, content.len() as u64);
        assert_eq!(
            manifest.content_sha256,
            <[u8; 32]>::from(Sha256::digest(&content))
        );
        assert_eq!(manifest.kind, FileKind::File);
        assert_eq!(
            read_manifest(&repository(), &mut store, id).unwrap(),
            manifest
        );
        assert_eq!(
            restore(&mut store, id).unwrap(),
            content,
            "{} bytes",
            content.len()
        );
    }
}

#[test]
fn an_empty_file_is_a_manifest_and_nothing_else() {
    let mut store = MemoryStore::default();
    let (_, manifest) = back_up(&mut store, "empty", &[]);
    assert_eq!(manifest.layout, ChunkLayout::Inline(Vec::new()));
    assert_eq!(store.objects.len(), 1);
}

#[test]
fn a_large_file_uses_chunk_lists_and_round_trips() {
    let content = incompressible(12 * 1024 * 1024 + 99, 4);
    let mut store = MemoryStore::default();
    // Limits lowered so that about a dozen chunks need several lists.
    let (id, manifest) = back_up_file_with_limits(
        &repository(),
        entry("big.bin"),
        content.as_slice(),
        &mut OsRandom,
        &mut store,
        2,
        3,
    )
    .unwrap();
    let ChunkLayout::ChunkLists(lists) = &manifest.layout else {
        panic!("expected chunk lists")
    };
    assert!(lists.len() >= 3, "{} lists", lists.len());
    assert!(
        lists[..lists.len() - 1]
            .iter()
            .all(|list| list.chunk_count == 3)
    );
    assert_eq!(
        lists.iter().map(|list| list.plain_bytes).sum::<u64>(),
        content.len() as u64
    );
    assert_eq!(store.ids_of(ObjectType::ChunkList).len(), lists.len());
    assert_eq!(restore(&mut store, id).unwrap(), content);
    assert_digests_agree(&mut store, id);
}

/// The three parties of ADR 0009, section 2: what the writer declared for
/// the manifest, what a server computes from the declared references of
/// every object below it, and what a restorer finds in the plaintext.
fn assert_digests_agree(store: &mut MemoryStore, id: ManifestId) {
    fn as_a_server(store: &MemoryStore, id: ObjectId) -> ReferenceDigest {
        let (references, _) = &store.declared[&key(id)];
        let children: Vec<_> = references
            .iter()
            .map(|child| (*child, as_a_server(store, *child)))
            .collect();
        reference_digest(id, &children)
    }
    let declared = store.declared[&key(id.into())].1;
    assert_eq!(as_a_server(store, id.into()), declared);

    let repository = repository();
    let manifest = read_manifest(&repository, store, id).unwrap();
    let found = restore_content(&repository, store, &manifest, &mut io::sink()).unwrap();
    assert_eq!(found.digest(id), declared);
    assert_ne!(
        found.digest(ManifestId::from_bytes([0xee; 16])),
        declared,
        "the digest names the manifest it belongs to"
    );
}

#[test]
fn writer_server_and_restorer_compute_the_same_reference_digest() {
    let mut store = MemoryStore::default();
    let (inline, _) = back_up(&mut store, "a.bin", &incompressible(3 * 1024 * 1024, 21));
    assert_digests_agree(&mut store, inline);
    let (empty, _) = back_up(&mut store, "empty", &[]);
    assert_digests_agree(&mut store, empty);
    let (link, _) = back_up_symlink(
        &repository(),
        entry("link"),
        b"a.bin",
        &mut OsRandom,
        &mut store,
    )
    .unwrap();
    assert_digests_agree(&mut store, link);

    // A restorer that is handed another chunk list than the writer stored
    // notices, even though each object it read was authentic.
    let content = incompressible(6 * 1024 * 1024, 22);
    let (listed, manifest) = back_up_file_with_limits(
        &repository(),
        entry("b.bin"),
        content.as_slice(),
        &mut OsRandom,
        &mut store,
        1,
        2,
    )
    .unwrap();
    let declared = store.declared[&key(listed.into())].1;
    let ChunkLayout::ChunkLists(lists) = &manifest.layout else {
        panic!("expected chunk lists")
    };
    let mut reordered = lists.clone();
    reordered.swap(0, 1);
    let forged = FileManifest {
        layout: ChunkLayout::ChunkLists(reordered),
        // The content digest of the forged order, so that only the graph differs.
        content_sha256: {
            let mut output = Vec::new();
            for list in [&lists[1], &lists[0]] {
                let plaintext = repository()
                    .open(list.id.into(), &store.objects[&key(list.id.into())])
                    .unwrap();
                for chunk in crate::manifest::decode_chunk_list(&plaintext).unwrap() {
                    let blob = store.objects[&key(chunk.id.into())].clone();
                    output.extend(repository().open_chunk(chunk.id, &blob).unwrap());
                }
            }
            for list in &lists[2..] {
                let plaintext = repository()
                    .open(list.id.into(), &store.objects[&key(list.id.into())])
                    .unwrap();
                for chunk in crate::manifest::decode_chunk_list(&plaintext).unwrap() {
                    let blob = store.objects[&key(chunk.id.into())].clone();
                    output.extend(repository().open_chunk(chunk.id, &blob).unwrap());
                }
            }
            Sha256::digest(&output).into()
        },
        ..manifest.clone()
    };
    let found = restore_content(&repository(), &mut store, &forged, &mut io::sink()).unwrap();
    assert_ne!(found.digest(listed), declared);
}

#[test]
fn a_file_at_the_inline_limit_stays_inline() {
    let content = incompressible(5 * 1024 * 1024, 5);
    let chunk_count = crate::chunking::Chunker::new(content.as_slice()).count();
    for (inline_limit, expect_inline) in [(chunk_count, true), (chunk_count - 1, false)] {
        let mut store = MemoryStore::default();
        let (id, manifest) = back_up_file_with_limits(
            &repository(),
            entry("edge.bin"),
            content.as_slice(),
            &mut OsRandom,
            &mut store,
            inline_limit,
            1000,
        )
        .unwrap();
        assert_eq!(
            matches!(manifest.layout, ChunkLayout::Inline(_)),
            expect_inline
        );
        assert_eq!(restore(&mut store, id).unwrap(), content);
    }
}

#[test]
fn a_symlink_is_stored_as_its_target() {
    let mut store = MemoryStore::default();
    let (id, manifest) = back_up_symlink(
        &repository(),
        entry("link"),
        b"../elsewhere/target",
        &mut OsRandom,
        &mut store,
    )
    .unwrap();
    assert_eq!(store.objects.len(), 1);
    let read = read_manifest(&repository(), &mut store, id).unwrap();
    assert_eq!(read, manifest);
    assert_eq!(
        read.kind,
        FileKind::Symlink {
            target: b"../elsewhere/target".to_vec()
        }
    );
    assert_eq!(restore(&mut store, id).unwrap(), b"");

    let empty_target =
        back_up_symlink(&repository(), entry("link"), b"", &mut OsRandom, &mut store);
    assert!(matches!(
        empty_target,
        Err(BackupError::Manifest(ManifestError::SymlinkTarget))
    ));
}

/// Deduplication: the same content, under another name and from another
/// device, adds a manifest and no chunk.
#[test]
fn identical_content_is_stored_once() {
    let content = incompressible(6 * 1024 * 1024, 6);
    let mut store = MemoryStore::default();
    let (first, first_manifest) = back_up(&mut store, "a/original.bin", &content);
    let chunks_after_first = store.ids_of(ObjectType::Chunk);

    let second_device = Repository::new(ACCOUNT, REPOSITORY, &secrets());
    let (second, second_manifest) = back_up_file(
        &second_device,
        entry("b/copy.bin"),
        content.as_slice(),
        &mut OsRandom,
        &mut store,
    )
    .unwrap();

    assert_eq!(store.ids_of(ObjectType::Chunk), chunks_after_first);
    assert_eq!(first_manifest.layout, second_manifest.layout);
    assert_ne!(first, second, "manifest IDs are random");
    assert_eq!(store.ids_of(ObjectType::Manifest).len(), 2);
    assert_eq!(restore(&mut store, second).unwrap(), content);
}

#[test]
fn an_unsafe_path_is_refused_before_anything_is_stored() {
    let mut store = MemoryStore::default();
    let outcome = back_up_file(
        &repository(),
        entry("../outside"),
        &b"content"[..],
        &mut OsRandom,
        &mut store,
    );
    assert!(matches!(
        outcome,
        Err(BackupError::Manifest(ManifestError::Path(
            PathError::DotComponent
        )))
    ));
    assert_eq!(store.puts, 0);
}

#[test]
fn a_failing_reader_or_sink_fails_the_backup_without_a_manifest() {
    struct FailsAfter(usize);
    impl io::Read for FailsAfter {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::Error::other("unplugged"));
            }
            let length = buffer.len().min(self.0);
            for (index, byte) in buffer[..length].iter_mut().enumerate() {
                *byte = (self.0 - index) as u8 ^ ((self.0 - index) >> 9) as u8;
            }
            self.0 -= length;
            Ok(length)
        }
    }
    let mut store = MemoryStore::default();
    let outcome = back_up_file(
        &repository(),
        entry("f"),
        FailsAfter(10 * 1024 * 1024),
        &mut OsRandom,
        &mut store,
    );
    assert!(matches!(outcome, Err(BackupError::Read(_))));
    assert!(store.ids_of(ObjectType::Manifest).is_empty());

    struct FullDisk;
    impl ObjectSink for FullDisk {
        type Error = &'static str;
        fn put(&mut self, _: SealedObject) -> Result<(), Self::Error> {
            Err("quota exceeded")
        }
    }
    let outcome = back_up_file(
        &repository(),
        entry("f"),
        &b"content"[..],
        &mut OsRandom,
        &mut FullDisk,
    );
    assert!(matches!(outcome, Err(BackupError::Store("quota exceeded"))));
}

/// C03: a flipped bit in any stored object fails the restore. Nothing is
/// reported as restored.
#[test]
fn a_flipped_bit_in_any_object_fails_the_restore() {
    let content = incompressible(5 * 1024 * 1024, 7);
    let mut pristine = MemoryStore::default();
    let (id, _) = back_up_file_with_limits(
        &repository(),
        entry("f"),
        content.as_slice(),
        &mut OsRandom,
        &mut pristine,
        1,
        2,
    )
    .unwrap();
    assert!(!pristine.ids_of(ObjectType::ChunkList).is_empty());

    for stored in pristine.objects.keys() {
        let length = pristine.objects[stored].len();
        // Header, first and last ciphertext byte, first and last tag byte.
        for position in [0, 4, 5, 9, 10, 21, 22, length - 17, length - 16, length - 1] {
            let mut store = pristine.clone();
            store.objects.get_mut(stored).unwrap()[position] ^= 0x10;
            let outcome = restore(&mut store, id);
            assert!(
                matches!(outcome, Err(RestoreError::Object { .. })),
                "type {} byte {position}: {outcome:?}",
                stored.0
            );
        }
    }
    assert_eq!(restore(&mut pristine, id).unwrap(), content);
}

/// C03: a failure at the last chunk comes after earlier chunks were
/// written. The function still returns an error, which is what keeps the
/// caller from publishing the partial output.
#[test]
fn a_late_failure_is_an_error_even_though_output_was_written() {
    let content = incompressible(5 * 1024 * 1024, 8);
    let mut store = MemoryStore::default();
    let (id, manifest) = back_up(&mut store, "f", &content);
    let ChunkLayout::Inline(chunks) = &manifest.layout else {
        panic!("expected inline chunks")
    };
    assert!(chunks.len() >= 2);
    store.blob_mut(chunks.last().unwrap().id.into())[30] ^= 1;

    let mut output = Vec::new();
    let manifest = read_manifest(&repository(), &mut store, id).unwrap();
    let outcome = restore_content(&repository(), &mut store, &manifest, &mut output);
    assert!(matches!(
        outcome,
        Err(RestoreError::Object {
            error: OpenError::Authentication,
            ..
        })
    ));
    assert!(!output.is_empty() && output.len() < content.len());
    assert_eq!(
        output,
        content[..output.len()],
        "what was written before the failure is verified content"
    );
}

/// C04: objects exchanged between IDs, or served under another type's ID.
#[test]
fn swapped_objects_fail_authentication() {
    let content = incompressible(5 * 1024 * 1024, 9);
    let mut store = MemoryStore::default();
    let (id, manifest) = back_up(&mut store, "f", &content);
    let ChunkLayout::Inline(chunks) = &manifest.layout else {
        panic!("expected inline chunks")
    };
    let (first, second) = (ObjectId::from(chunks[0].id), ObjectId::from(chunks[1].id));

    let mut swapped = store.clone();
    let first_blob = swapped.blob_mut(first).clone();
    let second_blob = std::mem::replace(swapped.blob_mut(second), first_blob);
    *swapped.blob_mut(first) = second_blob;
    assert!(matches!(
        restore(&mut swapped, id),
        Err(RestoreError::Object {
            error: OpenError::Authentication,
            ..
        })
    ));

    let (other_id, _) = back_up(&mut store, "other", b"another file");
    let mut wrong_manifest = store.clone();
    *wrong_manifest.blob_mut(id.into()) = store.blob_mut(other_id.into()).clone();
    assert!(matches!(
        restore(&mut wrong_manifest, id),
        Err(RestoreError::Object {
            error: OpenError::Authentication,
            ..
        })
    ));

    let mut chunk_as_manifest = store.clone();
    *chunk_as_manifest.blob_mut(id.into()) = store.blob_mut(first).clone();
    assert!(matches!(
        restore(&mut chunk_as_manifest, id),
        Err(RestoreError::Object { .. })
    ));
}

/// C04: a manifest that is authentic and lies. Only a key holder can make
/// one; the restore still refuses each lie by the check that owns it.
#[test]
fn an_authentic_manifest_that_does_not_fit_its_chunks_is_refused() {
    let content = incompressible(5 * 1024 * 1024, 10);
    let repository = repository();
    let mut store = MemoryStore::default();
    let (_, manifest) = back_up(&mut store, "f", &content);
    let ChunkLayout::Inline(chunks) = manifest.layout.clone() else {
        panic!("expected inline chunks")
    };
    assert!(chunks.len() >= 3);

    let mut restore_forged = |layout: Vec<ChunkRef>, size: u64| {
        let forged = FileManifest {
            layout: ChunkLayout::Inline(layout),
            size,
            ..manifest.clone()
        };
        let mut output = Vec::new();
        restore_content(&repository, &mut store, &forged, &mut output).map(|_| output)
    };

    let mut reordered = chunks.clone();
    reordered.swap(0, 1);
    assert!(matches!(
        restore_forged(reordered, manifest.size),
        Err(RestoreError::Inconsistent(Inconsistency::ContentDigest))
    ));

    let without_last = chunks[..chunks.len() - 1].to_vec();
    let shorter = manifest.size - u64::from(chunks.last().unwrap().plain_len);
    assert!(matches!(
        restore_forged(without_last.clone(), shorter),
        Err(RestoreError::Inconsistent(Inconsistency::ContentDigest))
    ));
    assert!(matches!(
        restore_forged(without_last, manifest.size),
        Err(RestoreError::Inconsistent(Inconsistency::FileSize))
    ));

    let mut repeated = chunks.clone();
    repeated[1] = repeated[0];
    let repeated_size = repeated
        .iter()
        .map(|chunk| u64::from(chunk.plain_len))
        .sum();
    assert!(matches!(
        restore_forged(repeated, repeated_size),
        Err(RestoreError::Inconsistent(Inconsistency::ContentDigest))
    ));

    let mut wrong_length = chunks.clone();
    wrong_length[0].plain_len += 1;
    wrong_length[1].plain_len -= 1;
    assert!(matches!(
        restore_forged(wrong_length, manifest.size),
        Err(RestoreError::Inconsistent(Inconsistency::ChunkLength))
    ));

    assert_eq!(restore_forged(chunks, manifest.size).unwrap(), content);
}

/// C04 for chunk lists: a list that is authentic and differs from its
/// reference in count or bytes.
#[test]
fn a_chunk_list_that_differs_from_its_reference_is_refused() {
    let content = incompressible(5 * 1024 * 1024, 11);
    let repository = repository();
    let mut store = MemoryStore::default();
    let (_, manifest) = back_up_file_with_limits(
        &repository,
        entry("f"),
        content.as_slice(),
        &mut OsRandom,
        &mut store,
        0,
        100,
    )
    .unwrap();
    let ChunkLayout::ChunkLists(lists) = manifest.layout.clone() else {
        panic!("expected chunk lists")
    };
    assert_eq!(lists.len(), 1);

    let mut restore_with = |chunk_count: u32, plain_bytes: u64| {
        let mut list = lists[0];
        list.chunk_count = chunk_count;
        list.plain_bytes = plain_bytes;
        let forged = FileManifest {
            layout: ChunkLayout::ChunkLists(vec![list]),
            size: plain_bytes,
            ..manifest.clone()
        };
        restore_content(&repository, &mut store, &forged, &mut io::sink())
    };
    assert!(matches!(
        restore_with(lists[0].chunk_count + 1, lists[0].plain_bytes),
        Err(RestoreError::Inconsistent(Inconsistency::ChunkListCount))
    ));
    assert!(matches!(
        restore_with(lists[0].chunk_count, lists[0].plain_bytes + 1),
        Err(RestoreError::Inconsistent(Inconsistency::ChunkListBytes))
    ));
    assert!(restore_with(lists[0].chunk_count, lists[0].plain_bytes).is_ok());
}

#[test]
fn a_missing_object_and_a_failing_writer_are_reported() {
    let content = incompressible(3 * 1024 * 1024, 12);
    let mut store = MemoryStore::default();
    let (id, manifest) = back_up(&mut store, "f", &content);
    let ChunkLayout::Inline(chunks) = &manifest.layout else {
        panic!("expected inline chunks")
    };

    struct NoSpace;
    impl Write for NoSpace {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("no space left"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let outcome = restore_content(&repository(), &mut store, &manifest, &mut NoSpace);
    assert!(matches!(outcome, Err(RestoreError::Write(_))));

    store.objects.remove(&key(chunks[0].id.into()));
    assert!(matches!(
        restore(&mut store, id),
        Err(RestoreError::Fetch { .. })
    ));
}

/// C07 at the level of the core: what the store holds, and so what a server
/// and the network would see, contains no plaintext from content, names,
/// paths or link targets.
#[test]
fn stored_objects_contain_no_plaintext_canaries() {
    const CONTENT_CANARY: &[u8] = b"CANARY-CONTENT-7f3a9c";
    const PATH_CANARY: &str = "CANARY-DIR-51be/CANARY-NAME-c0de.txt";
    const TARGET_CANARY: &[u8] = b"/CANARY-TARGET-9e1d";

    let mut content = incompressible(3 * 1024 * 1024, 13);
    for offset in [0, 1_000_000, content.len() - CONTENT_CANARY.len()] {
        content[offset..offset + CONTENT_CANARY.len()].copy_from_slice(CONTENT_CANARY);
    }
    let mut store = MemoryStore::default();
    let (file, _) = back_up(&mut store, PATH_CANARY, &content);
    // A small compressible file as well: its canary must not survive as a literal either.
    back_up(
        &mut store,
        PATH_CANARY,
        &[CONTENT_CANARY, &[b' '; 200]].concat(),
    );
    back_up_symlink(
        &repository(),
        entry(PATH_CANARY),
        TARGET_CANARY,
        &mut OsRandom,
        &mut store,
    )
    .unwrap();

    let needles: [&[u8]; 6] = [
        CONTENT_CANARY,
        b"CANARY-DIR",
        b"CANARY-NAME",
        TARGET_CANARY,
        b"CANARY",
        b"bakkit/v1/file-manifest",
    ];
    for ((object_type, id), blob) in &store.objects {
        for needle in needles {
            assert!(
                !blob.windows(needle.len()).any(|window| window == needle),
                "type {object_type}: {:?} is readable in a stored object",
                String::from_utf8_lossy(needle)
            );
            assert!(!id.windows(needle.len()).any(|window| window == needle));
        }
    }
    assert_eq!(restore(&mut store, file).unwrap(), content);
}

/// C08 at the level of the core: a device with nothing but the 24 words,
/// the public account and repository IDs and what the server holds gets the
/// bytes back. No state of the original device is involved.
#[test]
fn recovery_needs_only_the_words_and_what_the_server_holds() {
    let binding = EnvelopeBinding {
        account_id: ACCOUNT,
        repository_id: REPOSITORY,
        epoch: 1,
    };
    let content = compressible(3 * 1024 * 1024);

    let (words, envelope, mut server, manifest_id) = {
        let mut random = OsRandom;
        let recovery = RecoverySecret::generate(&mut random);
        let secrets = RepositorySecrets::generate(&mut random);
        let envelope = seal_envelope(
            &recovery,
            &binding,
            &secrets,
            KdfParams::MINIMUM,
            &mut random,
        )
        .unwrap();
        let original_device = Repository::new(ACCOUNT, REPOSITORY, &secrets);
        let mut server = MemoryStore::default();
        let (manifest_id, _) = back_up_file(
            &original_device,
            entry("notes/plan.txt"),
            content.as_slice(),
            &mut random,
            &mut server,
        )
        .unwrap();
        (recovery.words().join(" "), envelope, server, manifest_id)
    };

    let recovery = RecoverySecret::parse(&words).unwrap();
    let secrets = open_envelope(&recovery, &binding, &envelope).unwrap();
    let new_device = Repository::new(ACCOUNT, REPOSITORY, &secrets);
    let manifest = read_manifest(&new_device, &mut server, manifest_id).unwrap();
    assert_eq!(manifest.relative_path, "notes/plan.txt");
    let mut restored = Vec::new();
    restore_content(&new_device, &mut server, &manifest, &mut restored).unwrap();
    assert_eq!(restored, content);
}

/// C12: someone holding everything the server has (every object, the
/// envelope, the public IDs) and not the recovery words. This shows that
/// the keys are not in the dump and that guessing words fails closed. It is
/// a key-separation test and says nothing about the strength of AES.
#[test]
fn a_full_server_dump_does_not_contain_what_decrypts_it() {
    let binding = EnvelopeBinding {
        account_id: ACCOUNT,
        repository_id: REPOSITORY,
        epoch: 1,
    };
    let mut random = OsRandom;
    let recovery = RecoverySecret::generate(&mut random);
    let secrets = RepositorySecrets::generate(&mut random);
    let envelope = seal_envelope(
        &recovery,
        &binding,
        &secrets,
        KdfParams::MINIMUM,
        &mut random,
    )
    .unwrap();
    let owner = Repository::new(ACCOUNT, REPOSITORY, &secrets);
    let mut server = MemoryStore::default();
    let (manifest_id, _) = back_up_file(
        &owner,
        entry("private.txt"),
        &b"owner's private data"[..],
        &mut random,
        &mut server,
    )
    .unwrap();

    let mut dump: Vec<u8> = envelope.clone();
    dump.extend_from_slice(ACCOUNT.as_bytes());
    dump.extend_from_slice(REPOSITORY.as_bytes());
    for ((_, id), blob) in &server.objects {
        dump.extend_from_slice(id);
        dump.extend_from_slice(blob);
    }
    let in_dump = |secret: &[u8]| dump.windows(secret.len()).any(|window| window == secret);
    for part in secrets.to_bytes().chunks(32) {
        assert!(!in_dump(part), "a repository secret is in the dump");
    }
    assert!(
        !in_dump(recovery.entropy()),
        "the recovery secret is in the dump"
    );
    assert!(
        !recovery
            .words()
            .iter()
            .any(|word| word.len() >= 6 && in_dump(word.as_bytes()))
    );

    let guess = RecoverySecret::generate(&mut random);
    assert_eq!(
        open_envelope(&guess, &binding, &envelope).unwrap_err(),
        EnvelopeError::Authentication
    );
    let guessed_secrets = RepositorySecrets::generate(&mut random);
    let attacker = Repository::new(ACCOUNT, REPOSITORY, &guessed_secrets);
    assert!(matches!(
        read_manifest(&attacker, &mut server, manifest_id),
        Err(RestoreError::Object {
            error: OpenError::Authentication,
            ..
        })
    ));
    // The owner, with the words, still reads it.
    let opened = open_envelope(&recovery, &binding, &envelope).unwrap();
    assert!(
        read_manifest(
            &Repository::new(ACCOUNT, REPOSITORY, &opened),
            &mut server,
            manifest_id
        )
        .is_ok()
    );
}

/// The random source is injected for IDs only; it never decides a nonce.
#[test]
fn object_ids_come_from_the_random_source_and_ciphertext_does_not() {
    struct Fixed(u8);
    impl RandomSource for Fixed {
        fn fill(&mut self, bytes: &mut [u8]) {
            bytes.fill(self.0);
        }
    }
    let mut first = MemoryStore::default();
    let mut second = MemoryStore::default();
    let (first_id, _) = back_up_file(
        &repository(),
        entry("f"),
        &b"same"[..],
        &mut Fixed(1),
        &mut first,
    )
    .unwrap();
    let (second_id, _) = back_up_file(
        &repository(),
        entry("f"),
        &b"same"[..],
        &mut Fixed(2),
        &mut second,
    )
    .unwrap();
    assert_eq!(first_id, ManifestId::from_bytes([1; 16]));
    assert_eq!(second_id, ManifestId::from_bytes([2; 16]));
    assert_eq!(
        first.ids_of(ObjectType::Chunk),
        second.ids_of(ObjectType::Chunk)
    );
    let chunk = first.ids_of(ObjectType::Chunk).remove(0);
    assert_eq!(
        first.objects[&(1, chunk.clone())],
        second.objects[&(1, chunk)]
    );
}

/// A store several simulated devices write to at once.
#[derive(Clone, Default)]
struct SharedStore(std::sync::Arc<std::sync::Mutex<MemoryStore>>);

impl ObjectSink for SharedStore {
    type Error = String;

    fn put(&mut self, object: SealedObject) -> Result<(), String> {
        self.0.lock().unwrap().put(object)
    }
}

/// Accepts a number of objects and then fails, like a connection that drops.
struct DropsAfter<'a> {
    store: &'a mut SharedStore,
    remaining: usize,
}

impl ObjectSink for DropsAfter<'_> {
    type Error = String;

    fn put(&mut self, object: SealedObject) -> Result<(), String> {
        if self.remaining == 0 {
            return Err("connection lost".into());
        }
        self.remaining -= 1;
        self.store.put(object)
    }
}

/// C11: the situations in which a naive design reuses a nonce, run against
/// the instrumented encryption boundary. `aead::encrypt` aborts the test on
/// a key and nonce meeting two inputs, and `MemoryStore::put` aborts it on
/// one ID arriving with two different ciphertexts. Afterwards the ledger is
/// checked against the allocation rules of ADR 0007, section 4.
#[test]
fn retries_concurrent_devices_repairs_and_rewraps_never_reuse_a_nonce() {
    use crate::aead::{self, audit};

    let shared_file = incompressible(5 * 1024 * 1024, 20);
    let mut store = SharedStore::default();

    // Concurrent devices holding the same secrets, with overlapping content.
    let devices: Vec<_> = (0..4u64)
        .map(|device| {
            let mut store = store.clone();
            let shared_file = shared_file.clone();
            std::thread::spawn(move || {
                let repository = Repository::new(ACCOUNT, REPOSITORY, &secrets());
                let own_file = incompressible(700_000, 100 + device);
                for content in [&shared_file, &own_file, &shared_file] {
                    back_up_file(
                        &repository,
                        entry("f"),
                        content.as_slice(),
                        &mut OsRandom,
                        &mut store,
                    )
                    .unwrap();
                }
            })
        })
        .collect();
    for device in devices {
        device
            .join()
            .expect("a device hit a nonce reuse or a ciphertext mismatch");
    }

    // A backup interrupted at every possible point, then retried in full.
    let interrupted = incompressible(3 * 1024 * 1024, 21);
    let chunk_count = crate::chunking::Chunker::new(interrupted.as_slice()).count();
    for accepted in 0..=chunk_count {
        let mut dropping = DropsAfter {
            store: &mut store,
            remaining: accepted,
        };
        let outcome = back_up_file(
            &repository(),
            entry("f"),
            interrupted.as_slice(),
            &mut OsRandom,
            &mut dropping,
        );
        assert!(
            matches!(outcome, Err(BackupError::Store(_))),
            "accepted {accepted}"
        );
    }
    let (retried, _) = back_up_file(
        &repository(),
        entry("f"),
        interrupted.as_slice(),
        &mut OsRandom,
        &mut store,
    )
    .unwrap();

    // Repair: every chunk sealed again from its plaintext.
    for chunk in crate::chunking::Chunker::new(shared_file.as_slice()) {
        let (id, blob) = repository().seal_chunk(&chunk.unwrap()).unwrap();
        store
            .put(SealedObject {
                id: id.into(),
                blob,
                references: Vec::new(),
                reference_digest: reference_digest(id.into(), &[]),
            })
            .unwrap();
    }

    // Rewrap: the same secrets under new recovery words, several times.
    let binding = EnvelopeBinding {
        account_id: ACCOUNT,
        repository_id: REPOSITORY,
        epoch: 1,
    };
    let mut envelopes = Vec::new();
    for _ in 0..5 {
        let recovery = RecoverySecret::generate(&mut OsRandom);
        envelopes.push(
            seal_envelope(
                &recovery,
                &binding,
                &secrets(),
                KdfParams::MINIMUM,
                &mut OsRandom,
            )
            .unwrap(),
        );
    }
    assert!(
        envelopes.iter().all(|envelope| envelopes
            .iter()
            .filter(|other| *other == envelope)
            .count()
            == 1)
    );

    let mut memory = store.0.lock().unwrap().clone();
    assert_eq!(restore(&mut memory, retried).unwrap(), interrupted);

    // The shared file's chunks were sealed by four devices, twice each, and
    // once more by the repair: one key, one nonce, one ciphertext.
    let repository = repository();
    for chunk in crate::chunking::Chunker::new(shared_file.as_slice()) {
        let id = repository.chunk_id(&chunk.unwrap());
        let key_use = audit::key_use(&repository.object_key_for_audit(id.into()));
        assert!(
            key_use.encryptions >= 9,
            "{} encryptions",
            key_use.encryptions
        );
        assert_eq!(key_use.nonces.len(), 1);
    }

    // Allocation rules over everything any test in this process encrypted.
    let keys = audit::all_keys();
    assert!(keys.len() > 20);
    for key_use in &keys {
        // `record` already refused one nonce with two inputs. The reverse:
        // one input never got two nonces under the same key.
        let mut inputs: Vec<_> = key_use.nonces.values().collect();
        inputs.sort();
        inputs.dedup();
        assert_eq!(
            inputs.len(),
            key_use.nonces.len(),
            "an input was encrypted under two nonces"
        );
        assert!(key_use.largest_input <= aead::MAX_INPUT);
        // Format limit is 2^20 inputs per object key; the design expects a
        // handful, and a key that sees more than that here is a regression.
        assert!(
            key_use.nonces.len() <= 4,
            "{} inputs under one key",
            key_use.nonces.len()
        );
    }
}
