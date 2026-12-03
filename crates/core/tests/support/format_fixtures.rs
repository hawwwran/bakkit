// SPDX-License-Identifier: AGPL-3.0-or-later
//! Checks of the core against `fixtures/format-v1/`, written against the
//! public API only and without anything that needs a native target, so the
//! same code runs as a native integration test and inside WebAssembly
//! (`crates/wasm/tests/parity.rs`). Two fixtures:
//!
//! - `vectors.json` comes from the independent PHP implementation; the core
//!   must read all of it and reproduce the bytes where the format fixes them.
//! - `rust-objects.json` is what the core itself seals from fixed inputs. The
//!   native build writes it, the WebAssembly build must produce the same
//!   bytes, and the PHP implementation must be able to open it.

use std::collections::{BTreeMap, VecDeque};

use bakkit_core::{
    AccountId, ChunkId, ChunkLayout, ChunkListId, ENVELOPE_LEN, EnvelopeBinding, FileEntry, FileId,
    FileKind, KdfParams, ManifestId, ObjectId, ObjectSink, ObjectSource, RandomSource,
    RecoverySecret, Repository, RepositoryId, RepositorySecrets, RootId, back_up_file,
    back_up_symlink, open_envelope, read_kdf_params, read_manifest, restore_content, seal_envelope,
};
use serde::{Deserialize, Serialize};

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn unhex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd hex length");
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex"))
        .collect()
}

fn unhex_array<const N: usize>(text: &str) -> [u8; N] {
    unhex(text)
        .try_into()
        .expect("hex value of the expected length")
}

/// Hands out exactly the bytes it was given, in order. A fixture decides
/// every "random" value, so the output can be compared byte for byte.
pub struct ScriptedRandom(VecDeque<u8>);

impl ScriptedRandom {
    pub fn new(bytes: impl IntoIterator<Item = u8>) -> Self {
        Self(bytes.into_iter().collect())
    }
}

impl RandomSource for ScriptedRandom {
    fn fill(&mut self, bytes: &mut [u8]) {
        for byte in bytes {
            *byte = self.0.pop_front().expect("the script has enough bytes");
        }
    }
}

/// C01: a few of the published BIP-39 vectors and a randomized round trip
/// through the system's random source, which in a browser is
/// `crypto.getRandomValues`.
pub fn check_recovery_words() {
    let published = [
        (
            [0x00; 32],
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art",
        ),
        (
            [0x7f; 32],
            "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title",
        ),
        (
            [0xff; 32],
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote",
        ),
    ];
    for (entropy, words) in published {
        assert_eq!(
            RecoverySecret::from_entropy(entropy).words().join(" "),
            words
        );
        assert_eq!(
            RecoverySecret::parse(words)
                .expect("published words parse")
                .words()
                .join(" "),
            words
        );
    }

    let mut seen = Vec::new();
    for _ in 0..50 {
        let words = RecoverySecret::generate(&mut bakkit_core::OsRandom)
            .words()
            .join(" ");
        assert_eq!(
            RecoverySecret::parse(&words)
                .expect("generated words parse")
                .words()
                .join(" "),
            words
        );
        assert!(
            !seen.contains(&words),
            "the system random source repeated a 256-bit value"
        );
        seen.push(words);
    }
}

#[derive(Default)]
pub struct MemoryStore(BTreeMap<(u8, Vec<u8>), Vec<u8>>);

fn store_key(id: ObjectId) -> (u8, Vec<u8>) {
    (id.object_type() as u8, id.as_bytes().to_vec())
}

impl ObjectSink for MemoryStore {
    type Error = String;

    fn put(&mut self, id: ObjectId, blob: Vec<u8>) -> Result<(), String> {
        self.0.insert(store_key(id), blob);
        Ok(())
    }
}

impl ObjectSource for MemoryStore {
    type Error = String;

    fn get(&mut self, id: ObjectId) -> Result<Vec<u8>, String> {
        self.0
            .get(&store_key(id))
            .cloned()
            .ok_or_else(|| format!("{id:?} is not in the fixture"))
    }
}

#[derive(Deserialize)]
struct Vectors {
    format: u32,
    account_id: String,
    repository_id: String,
    epoch: u64,
    recovery_entropy: String,
    secrets: VectorSecrets,
    envelopes: Vec<VectorEnvelope>,
    chunks: Vec<VectorChunk>,
    files: Vec<VectorFile>,
}

#[derive(Deserialize)]
struct VectorSecrets {
    read_auth_seed: String,
    management_auth_seed: String,
}

#[derive(Deserialize)]
struct VectorEnvelope {
    memory_kib: u32,
    iterations: u32,
    parallelism: u32,
    salt: String,
    nonce: String,
    envelope: String,
}

#[derive(Deserialize)]
struct VectorChunk {
    name: String,
    plaintext: String,
    chunk_id: String,
    blob: String,
    rust_seals_the_same_bytes: bool,
}

#[derive(Deserialize)]
struct VectorFile {
    name: String,
    manifest_id: String,
    root_id: String,
    file_id: String,
    kind: u8,
    relative_path: String,
    mode: u32,
    mtime_ns: i64,
    symlink_target: String,
    layout: String,
    chunk_lengths: Vec<u32>,
    content: String,
    content_sha256: String,
    objects: Vec<StoredObject>,
}

#[derive(Serialize, Deserialize)]
struct StoredObject {
    #[serde(rename = "type")]
    object_type: u8,
    id: String,
    blob: String,
}

fn object_id(object_type: u8, id: &str) -> ObjectId {
    match object_type {
        1 => ChunkId::from_bytes(unhex_array(id)).into(),
        2 => ManifestId::from_bytes(unhex_array(id)).into(),
        3 => ChunkListId::from_bytes(unhex_array(id)).into(),
        other => panic!("unknown object type {other} in a fixture"),
    }
}

/// Everything in `vectors.json`: envelopes in both directions, chunks in
/// both directions where the bytes are fixed, and whole files restored from
/// objects the other implementation sealed.
pub fn check_reference_vectors(json: &str) {
    let vectors: Vectors = serde_json::from_str(json).expect("vectors.json parses");
    assert_eq!(vectors.format, bakkit_core::REPOSITORY_FORMAT_VERSION);
    let binding = EnvelopeBinding {
        account_id: AccountId::from_bytes(unhex_array(&vectors.account_id)),
        repository_id: RepositoryId::from_bytes(unhex_array(&vectors.repository_id)),
        epoch: vectors.epoch,
    };
    let recovery = RecoverySecret::from_entropy(unhex_array(&vectors.recovery_entropy));

    assert!(vectors.envelopes.len() >= 2);
    let mut opened: Option<RepositorySecrets> = None;
    for vector in &vectors.envelopes {
        let envelope = unhex(&vector.envelope);
        let params = KdfParams {
            memory_kib: vector.memory_kib,
            iterations: vector.iterations,
            parallelism: vector.parallelism,
        };
        assert_eq!(envelope.len(), ENVELOPE_LEN);
        assert_eq!(read_kdf_params(&envelope), Ok(params));

        let secrets =
            open_envelope(&recovery, &binding, &envelope).expect("the reference envelope opens");
        assert_eq!(
            hex(secrets.read_auth_seed()),
            vectors.secrets.read_auth_seed
        );
        assert_eq!(
            hex(secrets.management_auth_seed()),
            vectors.secrets.management_auth_seed
        );

        // The other direction: the same salt and nonce give the same envelope.
        let mut random = ScriptedRandom::new([unhex(&vector.salt), unhex(&vector.nonce)].concat());
        let sealed = seal_envelope(&recovery, &binding, &secrets, params, &mut random)
            .expect("sealing works");
        assert_eq!(
            hex(&sealed),
            vector.envelope,
            "envelope with {} KiB",
            vector.memory_kib
        );
        opened = Some(secrets);
    }
    let secrets = opened.expect("at least one envelope");
    let repository = Repository::new(binding.account_id, binding.repository_id, &secrets);

    assert!(
        vectors
            .chunks
            .iter()
            .any(|chunk| chunk.rust_seals_the_same_bytes)
    );
    assert!(
        vectors
            .chunks
            .iter()
            .any(|chunk| !chunk.rust_seals_the_same_bytes)
    );
    for vector in &vectors.chunks {
        let plaintext = unhex(&vector.plaintext);
        let id = repository.chunk_id(&plaintext);
        assert_eq!(
            hex(id.as_bytes()),
            vector.chunk_id,
            "chunk ID of {:?}",
            vector.name
        );
        assert_eq!(
            repository.open_chunk(id, &unhex(&vector.blob)).as_deref(),
            Ok(plaintext.as_slice()),
            "{}",
            vector.name
        );
        if vector.rust_seals_the_same_bytes {
            let (_, blob) = repository.seal_chunk(&plaintext).expect("sealing works");
            assert_eq!(hex(&blob), vector.blob, "sealed bytes of {:?}", vector.name);
        }
    }

    assert!(
        vectors
            .files
            .iter()
            .any(|file| file.layout == "chunk_lists")
    );
    for vector in &vectors.files {
        let mut store = MemoryStore::default();
        for object in &vector.objects {
            store
                .put(
                    object_id(object.object_type, &object.id),
                    unhex(&object.blob),
                )
                .expect("the store accepts");
        }
        let manifest = read_manifest(
            &repository,
            &mut store,
            ManifestId::from_bytes(unhex_array(&vector.manifest_id)),
        )
        .unwrap_or_else(|error| panic!("manifest of {:?}: {error}", vector.name));
        assert_eq!(
            manifest.root_id,
            RootId::from_bytes(unhex_array(&vector.root_id))
        );
        assert_eq!(
            manifest.file_id,
            FileId::from_bytes(unhex_array(&vector.file_id))
        );
        assert_eq!(manifest.relative_path, vector.relative_path);
        assert_eq!(manifest.mode, vector.mode);
        assert_eq!(manifest.mtime_ns, vector.mtime_ns);
        assert_eq!(hex(&manifest.content_sha256), vector.content_sha256);
        match (&manifest.kind, vector.kind) {
            (FileKind::File, 1) => assert_eq!(vector.symlink_target, ""),
            (FileKind::Symlink { target }, 2) => assert_eq!(hex(target), vector.symlink_target),
            (kind, expected) => panic!("{:?}: kind {kind:?}, expected {expected}", vector.name),
        }
        match &manifest.layout {
            ChunkLayout::Inline(chunks) => {
                assert_eq!(vector.layout, "inline");
                assert_eq!(
                    chunks
                        .iter()
                        .map(|chunk| chunk.plain_len)
                        .collect::<Vec<_>>(),
                    vector.chunk_lengths
                );
            }
            ChunkLayout::ChunkLists(lists) => {
                assert_eq!(vector.layout, "chunk_lists");
                assert_eq!(
                    lists
                        .iter()
                        .map(|list| list.chunk_count as usize)
                        .sum::<usize>(),
                    vector.chunk_lengths.len()
                );
            }
        }
        let mut restored = Vec::new();
        restore_content(&repository, &mut store, &manifest, &mut restored)
            .unwrap_or_else(|error| panic!("restore of {:?}: {error}", vector.name));
        assert_eq!(
            hex(&restored),
            vector.content,
            "content of {:?}",
            vector.name
        );
    }
}

#[derive(Serialize, Deserialize)]
struct EmittedObjects {
    comment: String,
    account_id: String,
    repository_id: String,
    epoch: u64,
    recovery_entropy: String,
    envelope: String,
    files: Vec<EmittedFile>,
    objects: Vec<StoredObject>,
}

#[derive(Serialize, Deserialize)]
struct EmittedFile {
    relative_path: String,
    kind: u8,
    mode: u32,
    mtime_ns: i64,
    size: u64,
    content_sha256: String,
    symlink_target: String,
    manifest_id: String,
    chunk_count: usize,
    content: ContentDescription,
}

/// How to rebuild a file's content without the objects: large files are
/// described, not embedded.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum ContentDescription {
    Literal { hex: String },
    Zeros { length: usize },
}

impl ContentDescription {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Self::Literal { hex } => unhex(hex),
            Self::Zeros { length } => vec![0; *length],
        }
    }
}

const ZEROS_LEN: usize = 9 * 1024 * 1024 + 5;

/// Seals a fixed set of files with fixed "random" values and returns the
/// result as JSON. Every target must return the same string.
pub fn emit_rust_objects() -> String {
    let entropy: [u8; 32] = std::array::from_fn(|index| 0x30 + index as u8);
    let recovery = RecoverySecret::from_entropy(entropy);
    // Four secrets, the envelope's salt and nonce, then 16 bytes per manifest ID.
    let mut random =
        ScriptedRandom::new((0..=255u8).cycle().skip(0x50).take(128 + 16 + 12 + 5 * 16));
    let secrets = RepositorySecrets::generate(&mut random);
    let binding = EnvelopeBinding {
        account_id: AccountId::from_bytes([0xac; 16]),
        repository_id: RepositoryId::from_bytes([0x4e; 16]),
        epoch: 3,
    };
    let envelope = seal_envelope(
        &recovery,
        &binding,
        &secrets,
        KdfParams::MINIMUM,
        &mut random,
    )
    .expect("sealing works");
    let repository = Repository::new(binding.account_id, binding.repository_id, &secrets);

    let entry = |file: u8, path: &str, mtime_ns: i64| FileEntry {
        root_id: RootId::from_bytes([0x70; 16]),
        file_id: FileId::from_bytes([file; 16]),
        relative_path: path.into(),
        mode: 0o100644,
        mtime_ns,
    };
    // Bytes DEFLATE cannot shrink, so this file's chunk is stored raw.
    let mut state = 0x1234_5678_9abc_def1_u64;
    let noise: Vec<u8> = (0..2000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect();
    let contents = [
        (
            "notes/small.txt",
            ContentDescription::Literal {
                hex: hex("Příliš žluťoučký kůň.\n".repeat(20).as_bytes()),
            },
        ),
        (
            "data/zeros.bin",
            ContentDescription::Zeros { length: ZEROS_LEN },
        ),
        (
            "data/noise.bin",
            ContentDescription::Literal { hex: hex(&noise) },
        ),
        ("empty", ContentDescription::Literal { hex: String::new() }),
    ];

    let mut store = MemoryStore::default();
    let mut files = Vec::new();
    for (index, (path, content)) in contents.into_iter().enumerate() {
        let (manifest_id, manifest) = back_up_file(
            &repository,
            entry(
                index as u8 + 1,
                path,
                1_790_000_000_000_000_000 + index as i64,
            ),
            content.bytes().as_slice(),
            &mut random,
            &mut store,
        )
        .expect("backing up to memory works");
        let ChunkLayout::Inline(chunks) = &manifest.layout else {
            panic!("fixture files are small enough to be inline")
        };
        files.push(EmittedFile {
            relative_path: manifest.relative_path.clone(),
            kind: 1,
            mode: manifest.mode,
            mtime_ns: manifest.mtime_ns,
            size: manifest.size,
            content_sha256: hex(&manifest.content_sha256),
            symlink_target: String::new(),
            manifest_id: hex(manifest_id.as_bytes()),
            chunk_count: chunks.len(),
            content,
        });
    }
    let (manifest_id, manifest) = back_up_symlink(
        &repository,
        entry(0x0f, "link", -5),
        b"notes/small.txt",
        &mut random,
        &mut store,
    )
    .expect("backing up to memory works");
    files.push(EmittedFile {
        relative_path: manifest.relative_path,
        kind: 2,
        mode: manifest.mode,
        mtime_ns: manifest.mtime_ns,
        size: 0,
        content_sha256: hex(&manifest.content_sha256),
        symlink_target: hex(b"notes/small.txt"),
        manifest_id: hex(manifest_id.as_bytes()),
        chunk_count: 0,
        content: ContentDescription::Literal { hex: String::new() },
    });

    let emitted = EmittedObjects {
        comment: "Objects sealed by bakkit-core from fixed inputs (crates/core/tests/support/format_fixtures.rs). \
                  All values are public test data."
            .into(),
        account_id: hex(binding.account_id.as_bytes()),
        repository_id: hex(binding.repository_id.as_bytes()),
        epoch: binding.epoch,
        recovery_entropy: hex(&entropy),
        envelope: hex(&envelope),
        files,
        objects: store
            .0
            .iter()
            .map(|((object_type, id), blob)| StoredObject { object_type: *object_type, id: hex(id), blob: hex(blob) })
            .collect(),
    };
    let mut json = serde_json::to_string_pretty(&emitted).expect("the fixture serializes");
    json.push('\n');
    json
}

/// What `rust-objects.json` promises, checked by restoring every file from
/// its objects with nothing but the recovery secret and the public IDs.
pub fn check_emitted_objects(json: &str) {
    let emitted: EmittedObjects = serde_json::from_str(json).expect("rust-objects.json parses");
    let binding = EnvelopeBinding {
        account_id: AccountId::from_bytes(unhex_array(&emitted.account_id)),
        repository_id: RepositoryId::from_bytes(unhex_array(&emitted.repository_id)),
        epoch: emitted.epoch,
    };
    let recovery = RecoverySecret::from_entropy(unhex_array(&emitted.recovery_entropy));
    let secrets =
        open_envelope(&recovery, &binding, &unhex(&emitted.envelope)).expect("the envelope opens");
    let repository = Repository::new(binding.account_id, binding.repository_id, &secrets);
    let mut store = MemoryStore::default();
    for object in &emitted.objects {
        store
            .put(
                object_id(object.object_type, &object.id),
                unhex(&object.blob),
            )
            .expect("the store accepts");
    }
    assert!(
        emitted.files.iter().any(|file| file.chunk_count >= 3),
        "a multi-chunk file is part of the fixture"
    );
    for file in &emitted.files {
        let manifest = read_manifest(
            &repository,
            &mut store,
            ManifestId::from_bytes(unhex_array(&file.manifest_id)),
        )
        .unwrap_or_else(|error| panic!("manifest of {}: {error}", file.relative_path));
        assert_eq!(manifest.relative_path, file.relative_path);
        assert_eq!(manifest.size, file.size);
        let mut restored = Vec::new();
        restore_content(&repository, &mut store, &manifest, &mut restored)
            .unwrap_or_else(|error| panic!("restore of {}: {error}", file.relative_path));
        assert!(
            restored == file.content.bytes(),
            "content of {}",
            file.relative_path
        );
    }
}
