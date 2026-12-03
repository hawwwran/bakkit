// SPDX-License-Identifier: AGPL-3.0-or-later
//! Writing a restored file version into a directory.
//!
//! The core verifies chunk by chunk and confirms the whole file only at the
//! end, so content goes to a temporary file next to the destination and gets
//! the destination name after the last check. A failed restore leaves no file
//! under the destination name and no temporary file behind; the one exception
//! is named at [`restore_to_directory`].
//!
//! Existing files are never replaced, and a path component that is a symlink
//! is refused. This guards against a manifest or an earlier restored link
//! steering a write out of the directory; it is not yet safe against another
//! process rearranging the directory while the restore runs (acceptance F05
//! and F10 cover that with the restore UI).
//!
//! The destination name is given with a hard link, which fails when the name
//! was taken while the restore ran; a rename would replace that file. The
//! price: a filesystem without hard links (FAT, exFAT) cannot be restored to
//! yet.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, BufWriter, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use bakkit_core::{
    ContentReferences, FileKind, FileManifest, ManifestError, ObjectSource, OsRandom, RandomSource,
    Repository, RestoreError, restore_content,
};

#[derive(Debug)]
pub enum RestoreToDiskError<E> {
    Manifest(ManifestError),
    /// Something already exists under the destination name.
    AlreadyExists(PathBuf),
    /// A directory on the way is a symlink or not a directory.
    UnsafeParent(PathBuf),
    Restore(RestoreError<E>),
    Io {
        path: PathBuf,
        error: io::Error,
    },
}

/// Restores one file version below `directory` and returns its path with
/// the objects the version referred to. On an error this call left nothing
/// under that path, with one exception: when only the final sync of the
/// parent directory failed, the entry is there.
pub fn restore_to_directory<S: ObjectSource>(
    repository: &Repository,
    source: &mut S,
    manifest: &FileManifest,
    directory: &Path,
) -> Result<(PathBuf, ContentReferences), RestoreToDiskError<S::Error>> {
    // The struct can be built by hand, so its rules are checked again here.
    manifest.validate().map_err(RestoreToDiskError::Manifest)?;
    let destination = directory.join(&manifest.relative_path);
    let parent = destination
        .parent()
        .expect("a validated relative path has a parent below the directory");
    create_parents(directory, parent)?;
    if fs::symlink_metadata(&destination).is_ok() {
        return Err(RestoreToDiskError::AlreadyExists(destination));
    }

    let references = match &manifest.kind {
        FileKind::Symlink { target } => {
            std::os::unix::fs::symlink(OsStr::from_bytes(target), &destination)
                .map_err(|error| taken_or_io(&destination, error))?;
            ContentReferences::default()
        }
        FileKind::File => {
            let temporary = TemporaryFile::create(parent)?;
            let mut writer = BufWriter::new(&temporary.file);
            let references = restore_content(repository, source, manifest, &mut writer)
                .map_err(RestoreToDiskError::Restore)?;
            writer
                .flush()
                .map_err(|error| io_error(&temporary.path, error))?;
            drop(writer);
            temporary.publish(manifest, &destination)?;
            references
        }
    };
    sync_directory(parent)?;
    Ok((destination, references))
}

fn create_parents<E>(directory: &Path, parent: &Path) -> Result<(), RestoreToDiskError<E>> {
    let below = parent
        .strip_prefix(directory)
        .expect("the parent is below the directory");
    let mut current = directory.to_path_buf();
    for component in below.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(RestoreToDiskError::UnsafeParent(current)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|error| io_error(&current, error))?;
            }
            Err(error) => return Err(io_error(&current, error)),
        }
    }
    Ok(())
}

/// Its name is removed on drop. Publishing gave the file a second name
/// before that, so only the temporary name goes.
struct TemporaryFile {
    path: PathBuf,
    file: File,
}

impl TemporaryFile {
    fn create<E>(directory: &Path) -> Result<Self, RestoreToDiskError<E>> {
        let mut suffix = [0u8; 8];
        OsRandom.fill(&mut suffix);
        let name: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = directory.join(format!(".bakkit-restore-{name}.tmp"));
        // Private until published: the content may be more sensitive than the
        // directory it lands in.
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| io_error(&path, error))?;
        Ok(Self { path, file })
    }

    fn publish<E>(
        self,
        manifest: &FileManifest,
        destination: &Path,
    ) -> Result<(), RestoreToDiskError<E>> {
        let failed = |error| io_error(&self.path, error);
        // Permission bits only: a restore does not hand out setuid or setgid.
        self.file
            .set_permissions(Permissions::from_mode(manifest.mode & 0o777))
            .map_err(failed)?;
        self.file
            .set_modified(modified_time(manifest.mtime_ns))
            .map_err(failed)?;
        self.file.sync_all().map_err(failed)?;
        fs::hard_link(&self.path, destination).map_err(|error| taken_or_io(destination, error))
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn modified_time(mtime_ns: i64) -> SystemTime {
    let offset = Duration::from_nanos(mtime_ns.unsigned_abs());
    if mtime_ns >= 0 {
        SystemTime::UNIX_EPOCH + offset
    } else {
        SystemTime::UNIX_EPOCH - offset
    }
}

/// Makes the new directory entry durable.
fn sync_directory<E>(directory: &Path) -> Result<(), RestoreToDiskError<E>> {
    File::open(directory)
        .and_then(|handle| handle.sync_all())
        .map_err(|error| io_error(directory, error))
}

/// For the call that creates the destination entry: the name may have been
/// taken since the check at the start.
fn taken_or_io<E>(destination: &Path, error: io::Error) -> RestoreToDiskError<E> {
    if error.kind() == io::ErrorKind::AlreadyExists {
        RestoreToDiskError::AlreadyExists(destination.to_path_buf())
    } else {
        io_error(destination, error)
    }
}

fn io_error<E>(path: &Path, error: io::Error) -> RestoreToDiskError<E> {
    RestoreToDiskError::Io {
        path: path.to_path_buf(),
        error,
    }
}

impl<E: fmt::Display> fmt::Display for RestoreToDiskError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Manifest(error) => write!(f, "{error}"),
            Self::AlreadyExists(path) => write!(
                f,
                "{} already exists; nothing was overwritten",
                path.display()
            ),
            Self::UnsafeParent(path) => write!(f, "{} is not a plain directory", path.display()),
            Self::Restore(error) => write!(f, "{error}"),
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for RestoreToDiskError<E> {}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::MetadataExt;

    use bakkit_core::{
        AccountId, ChunkLayout, FileEntry, FileId, ObjectId, ObjectSink, PathError, RepositoryId,
        RepositorySecrets, RootId, SealedObject, back_up_file, back_up_symlink,
    };

    use super::*;

    #[derive(Default)]
    struct MemoryStore(BTreeMap<(u8, Vec<u8>), Vec<u8>>);

    fn key(id: ObjectId) -> (u8, Vec<u8>) {
        (id.object_type() as u8, id.as_bytes().to_vec())
    }

    impl ObjectSink for MemoryStore {
        type Error = String;
        fn put(&mut self, SealedObject { id, blob, .. }: SealedObject) -> Result<(), String> {
            self.0.insert(key(id), blob);
            Ok(())
        }
    }

    impl ObjectSource for MemoryStore {
        type Error = String;
        fn get(&mut self, id: ObjectId) -> Result<Vec<u8>, String> {
            self.0
                .get(&key(id))
                .cloned()
                .ok_or_else(|| "no such object".to_owned())
        }
    }

    /// A directory under the system's temporary directory, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let mut suffix = [0u8; 8];
            OsRandom.fill(&mut suffix);
            let name: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
            let path = std::env::temp_dir().join(format!("bakkit-test-{name}"));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn entries(&self, below: &str) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.0.join(below))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn repository() -> Repository {
        let secrets = RepositorySecrets::generate(&mut OsRandom);
        Repository::new(
            AccountId::from_bytes([1; 16]),
            RepositoryId::from_bytes([2; 16]),
            &secrets,
        )
    }

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            root_id: RootId::from_bytes([3; 16]),
            file_id: FileId::from_bytes([4; 16]),
            relative_path: path.into(),
            mode: 0o104750, // setuid set on purpose
            mtime_ns: 1_700_000_000_123_456_789,
        }
    }

    /// Bytes without repetition, long enough for several chunks.
    fn content(length: usize) -> Vec<u8> {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect()
    }

    #[test]
    fn a_restored_file_has_its_content_mode_and_time() {
        let (repository, scratch, mut store) =
            (repository(), Scratch::new(), MemoryStore::default());
        let original = content(3 * 1024 * 1024);
        let (_, manifest) = back_up_file(
            &repository,
            entry("a/b/report.bin"),
            original.as_slice(),
            &mut OsRandom,
            &mut store,
        )
        .unwrap();

        let (path, _) =
            restore_to_directory(&repository, &mut store, &manifest, &scratch.0).unwrap();
        assert_eq!(path, scratch.0.join("a/b/report.bin"));
        assert_eq!(fs::read(&path).unwrap(), original);
        let metadata = fs::metadata(&path).unwrap();
        assert_eq!(
            metadata.mode() & 0o7777,
            0o750,
            "permission bits restored, setuid dropped"
        );
        assert_eq!(metadata.mtime(), 1_700_000_000);
        assert_eq!(metadata.mtime_nsec(), 123_456_789);
        assert_eq!(
            scratch.entries("a/b"),
            ["report.bin"],
            "no temporary file is left"
        );
    }

    /// C03: the last chunk fails after earlier ones were written. Nothing
    /// appears under the destination name and the temporary file is gone.
    #[test]
    fn a_failed_restore_publishes_nothing() {
        let (repository, scratch, mut store) =
            (repository(), Scratch::new(), MemoryStore::default());
        let original = content(5 * 1024 * 1024);
        let (_, manifest) = back_up_file(
            &repository,
            entry("dir/file.bin"),
            original.as_slice(),
            &mut OsRandom,
            &mut store,
        )
        .unwrap();
        let ChunkLayout::Inline(chunks) = &manifest.layout else {
            panic!("expected inline chunks")
        };
        assert!(chunks.len() >= 2);
        store
            .0
            .get_mut(&key(chunks.last().unwrap().id.into()))
            .unwrap()[40] ^= 1;

        let outcome = restore_to_directory(&repository, &mut store, &manifest, &scratch.0);
        assert!(matches!(
            outcome,
            Err(RestoreToDiskError::Restore(RestoreError::Object { .. }))
        ));
        assert!(
            scratch.entries("dir").is_empty(),
            "left behind: {:?}",
            scratch.entries("dir")
        );
    }

    #[test]
    fn an_existing_file_is_not_overwritten() {
        let (repository, scratch, mut store) =
            (repository(), Scratch::new(), MemoryStore::default());
        let (_, manifest) = back_up_file(
            &repository,
            entry("kept.txt"),
            &b"from the backup"[..],
            &mut OsRandom,
            &mut store,
        )
        .unwrap();
        fs::write(scratch.0.join("kept.txt"), "already here").unwrap();

        let outcome = restore_to_directory(&repository, &mut store, &manifest, &scratch.0);
        assert!(matches!(outcome, Err(RestoreToDiskError::AlreadyExists(_))));
        assert_eq!(
            fs::read(scratch.0.join("kept.txt")).unwrap(),
            b"already here"
        );
        assert_eq!(scratch.entries(""), ["kept.txt"]);
    }

    /// F10: names are bytes. Two that a person reads as the same word,
    /// composed and decomposed, are two files, and both come back; a name
    /// with a backslash or a newline is a name and not a way out.
    #[test]
    fn names_that_only_look_alike_or_look_like_paths_are_each_restored() {
        let (repository, scratch, mut store) =
            (repository(), Scratch::new(), MemoryStore::default());
        let names = [
            "caf\u{e9}.txt",
            "cafe\u{301}.txt",
            "..\\up.txt",
            "line\nbreak.txt",
            "\u{202e}txt.exe",
        ];
        for name in names {
            let (_, manifest) = back_up_file(
                &repository,
                entry(&format!("d/{name}")),
                name.as_bytes(),
                &mut OsRandom,
                &mut store,
            )
            .unwrap();
            let (path, _) =
                restore_to_directory(&repository, &mut store, &manifest, &scratch.0).unwrap();
            assert_eq!(path, scratch.0.join("d").join(name));
            assert_eq!(fs::read(&path).unwrap(), name.as_bytes());
        }
        let mut expected: Vec<&str> = names.to_vec();
        expected.sort_unstable();
        assert_eq!(scratch.entries("d"), expected);
        assert_eq!(scratch.entries(""), ["d"], "nothing beside the directory");
    }

    /// Hands out objects and, on the first request, puts a file under the
    /// name the running restore is going to use.
    struct TakesTheName<'a> {
        store: &'a mut MemoryStore,
        destination: PathBuf,
    }

    impl ObjectSource for TakesTheName<'_> {
        type Error = String;
        fn get(&mut self, id: ObjectId) -> Result<Vec<u8>, String> {
            if !self.destination.exists() {
                fs::write(&self.destination, "saved meanwhile").unwrap();
            }
            self.store.get(id)
        }
    }

    #[test]
    fn a_file_that_appears_during_the_restore_is_not_overwritten() {
        let (repository, scratch, mut store) =
            (repository(), Scratch::new(), MemoryStore::default());
        let (_, manifest) = back_up_file(
            &repository,
            entry("report.bin"),
            content(600 * 1024).as_slice(),
            &mut OsRandom,
            &mut store,
        )
        .unwrap();
        let destination = scratch.0.join("report.bin");
        let mut source = TakesTheName {
            store: &mut store,
            destination: destination.clone(),
        };

        let outcome = restore_to_directory(&repository, &mut source, &manifest, &scratch.0);
        assert!(matches!(outcome, Err(RestoreToDiskError::AlreadyExists(_))));
        assert_eq!(fs::read(&destination).unwrap(), b"saved meanwhile");
        assert_eq!(scratch.entries(""), ["report.bin"]);
    }

    #[test]
    fn a_symlink_is_restored_as_a_link_and_never_written_through() {
        let (repository, scratch, mut store) =
            (repository(), Scratch::new(), MemoryStore::default());
        let outside = Scratch::new();
        let (_, link) = back_up_symlink(
            &repository,
            entry("escape"),
            outside.0.as_os_str().as_bytes(),
            &mut OsRandom,
            &mut store,
        )
        .unwrap();
        let (path, _) = restore_to_directory(&repository, &mut store, &link, &scratch.0).unwrap();
        assert_eq!(fs::read_link(&path).unwrap(), outside.0);

        // A later file whose path goes through the restored link stays out.
        let (_, through) = back_up_file(
            &repository,
            entry("escape/planted.txt"),
            &b"x"[..],
            &mut OsRandom,
            &mut store,
        )
        .unwrap();
        let outcome = restore_to_directory(&repository, &mut store, &through, &scratch.0);
        assert!(matches!(outcome, Err(RestoreToDiskError::UnsafeParent(_))));
        assert!(
            outside.entries("").is_empty(),
            "a file was written outside the restore directory"
        );

        // The link itself is not replaced either.
        let (_, same_name) = back_up_file(
            &repository,
            entry("escape"),
            &b"x"[..],
            &mut OsRandom,
            &mut store,
        )
        .unwrap();
        let outcome = restore_to_directory(&repository, &mut store, &same_name, &scratch.0);
        assert!(matches!(outcome, Err(RestoreToDiskError::AlreadyExists(_))));
    }

    #[test]
    fn a_hand_built_manifest_with_an_unsafe_path_is_refused() {
        let (repository, scratch, mut store) =
            (repository(), Scratch::new(), MemoryStore::default());
        let (_, manifest) = back_up_file(
            &repository,
            entry("ok.txt"),
            &b"x"[..],
            &mut OsRandom,
            &mut store,
        )
        .unwrap();
        for (path, error) in [
            ("../outside.txt", PathError::DotComponent),
            ("/tmp/outside.txt", PathError::Absolute),
        ] {
            let forged = FileManifest {
                relative_path: path.into(),
                ..manifest.clone()
            };
            let outcome = restore_to_directory(&repository, &mut store, &forged, &scratch.0);
            assert!(
                matches!(outcome, Err(RestoreToDiskError::Manifest(ManifestError::Path(found))) if found == error)
            );
        }
        assert!(scratch.entries("").is_empty());
    }

    #[test]
    fn a_file_dated_before_1970_keeps_its_time() {
        let (repository, scratch, mut store) =
            (repository(), Scratch::new(), MemoryStore::default());
        let old = FileEntry {
            mtime_ns: -86_400_000_000_000,
            ..entry("old.txt")
        };
        let (_, manifest) =
            back_up_file(&repository, old, &b"x"[..], &mut OsRandom, &mut store).unwrap();
        let (path, _) =
            restore_to_directory(&repository, &mut store, &manifest, &scratch.0).unwrap();
        assert_eq!(fs::metadata(path).unwrap().mtime(), -86_400);
    }
}
