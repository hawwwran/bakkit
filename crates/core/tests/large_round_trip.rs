// SPDX-License-Identifier: AGPL-3.0-or-later
//! A file much larger than memory should allow, streamed through backup and
//! restore with the objects on disk. Shows that both directions hold a few
//! chunks at a time and not the file. `BAKKIT_LARGE_TEST_MIB` sets the size;
//! the milestone verifier runs it with 1024.

use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use bakkit_core::{
    AccountId, ChunkLayout, FileEntry, FileId, ObjectId, ObjectSink, ObjectSource, OsRandom,
    Repository, RepositoryId, RepositorySecrets, RootId, SealedObject, back_up_file, read_manifest,
    restore_content,
};

const DEFAULT_MIB: u64 = 96;
/// Peak resident memory allowed for the whole test, whatever the file size.
const MEMORY_LIMIT_KIB: u64 = 160 * 1024;

/// Endless deterministic bytes: half noise, half repetition, so that the
/// chunker finds boundaries and DEFLATE still has something to do.
struct Generated {
    state: u64,
    remaining: u64,
}

impl Generated {
    fn new(length: u64) -> Self {
        Self {
            state: 0x0bad_c0de_1234_5678,
            remaining: length,
        }
    }
}

impl Read for Generated {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = buffer
            .len()
            .min(usize::try_from(self.remaining).unwrap_or(usize::MAX));
        for byte in &mut buffer[..length] {
            self.state ^= self.state << 13;
            self.state ^= self.state >> 7;
            self.state ^= self.state << 17;
            *byte = (self.state >> 32) as u8 & 0x0f;
        }
        self.remaining -= length as u64;
        Ok(length)
    }
}

/// Compares what is written with the generated stream, keeping nothing.
struct ExpectGenerated {
    expected: Generated,
    scratch: Vec<u8>,
    written: u64,
}

impl Write for ExpectGenerated {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.scratch.resize(bytes.len(), 0);
        let produced = self.expected.read(&mut self.scratch)?;
        if produced != bytes.len() || self.scratch != bytes {
            return Err(io::Error::other(format!(
                "restored bytes differ near offset {}",
                self.written
            )));
        }
        self.written += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One file per object, the way a server keeps them.
struct DiskStore {
    directory: PathBuf,
    objects: u64,
    bytes: u64,
}

impl DiskStore {
    fn path(&self, id: ObjectId) -> PathBuf {
        let name: String = id
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.directory
            .join(format!("{}-{name}", id.object_type() as u8))
    }
}

impl ObjectSink for DiskStore {
    type Error = io::Error;

    fn put(&mut self, SealedObject { id, blob, .. }: SealedObject) -> io::Result<()> {
        self.objects += 1;
        self.bytes += blob.len() as u64;
        fs::write(self.path(id), blob)
    }
}

impl ObjectSource for DiskStore {
    type Error = io::Error;

    fn get(&mut self, id: ObjectId) -> io::Result<Vec<u8>> {
        fs::read(self.path(id))
    }
}

fn peak_memory_kib() -> u64 {
    let status = fs::read_to_string("/proc/self/status").expect("/proc/self/status is readable");
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .expect("VmHWM is reported");
    line.trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .expect("VmHWM is a number")
}

#[test]
fn a_large_file_streams_through_backup_and_restore_in_bounded_memory() {
    let mebibytes = std::env::var("BAKKIT_LARGE_TEST_MIB")
        .map_or(DEFAULT_MIB, |value| value.parse().expect("a size in MiB"));
    let length = mebibytes * 1024 * 1024 + 4321;

    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("large-round-trip-{}", std::process::id()));
    fs::create_dir_all(&directory).expect("the scratch directory can be created");
    let mut store = DiskStore {
        directory: directory.clone(),
        objects: 0,
        bytes: 0,
    };

    let secrets = RepositorySecrets::generate(&mut OsRandom);
    let repository = Repository::new(
        AccountId::from_bytes([5; 16]),
        RepositoryId::from_bytes([6; 16]),
        &secrets,
    );
    let entry = FileEntry {
        root_id: RootId::from_bytes([7; 16]),
        file_id: FileId::from_bytes([8; 16]),
        relative_path: "large.bin".into(),
        mode: 0o100644,
        mtime_ns: 0,
    };

    let outcome = (|| -> Result<(u64, usize), Box<dyn std::error::Error>> {
        let (manifest_id, manifest) = back_up_file(
            &repository,
            entry,
            Generated::new(length),
            &mut OsRandom,
            &mut store,
        )
        .map_err(|error| error.to_string())?;
        assert_eq!(manifest.size, length);
        let chunk_count = match &manifest.layout {
            ChunkLayout::Inline(chunks) => chunks.len(),
            ChunkLayout::ChunkLists(lists) => {
                lists.iter().map(|list| list.chunk_count as usize).sum()
            }
        };

        let read_back = read_manifest(&repository, &mut store, manifest_id)
            .map_err(|error| error.to_string())?;
        assert_eq!(read_back, manifest);
        let mut output = ExpectGenerated {
            expected: Generated::new(length),
            scratch: Vec::new(),
            written: 0,
        };
        restore_content(&repository, &mut store, &read_back, &mut output)
            .map_err(|error| error.to_string())?;
        Ok((output.written, chunk_count))
    })();
    let stored = (store.objects, store.bytes);
    fs::remove_dir_all(&directory).expect("the scratch directory can be removed");

    let (restored, chunk_count) = outcome.expect("backup and restore succeed");
    assert_eq!(restored, length);
    let peak = peak_memory_kib();
    println!(
        "large round trip: {mebibytes} MiB, {chunk_count} chunks, {} objects, {} MiB stored, peak memory {} MiB",
        stored.0,
        stored.1 / (1024 * 1024),
        peak / 1024
    );
    assert!(
        chunk_count as u64 >= mebibytes / 4,
        "the content was cut into chunks"
    );
    assert!(stored.1 < length, "compression had an effect");
    assert!(
        peak < MEMORY_LIMIT_KIB,
        "peak memory {peak} KiB exceeds the limit of {MEMORY_LIMIT_KIB} KiB"
    );
}
