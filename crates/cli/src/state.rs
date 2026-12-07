// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a backing-up command line keeps between runs: the device key,
//! which directory is which root, and the one account they are for.
//!
//! The desktop application keeps the device key in the system keyring and
//! its roots in its database. This directory is the command line's stand-in
//! for both, for tests and emergencies. A restore needs none of it.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use bakkit_core::{OsRandom, RandomSource, RootId};
use zeroize::Zeroizing;

const DEVICE_KEY_FILE: &str = "device-key";
const ROOTS_FILE: &str = "roots";
const ACCOUNT_FILE: &str = "account";

pub struct StateDirectory(PathBuf);

#[derive(Debug)]
pub enum StateError {
    Io {
        path: PathBuf,
        error: io::Error,
    },
    /// The file can be read by others; a key in it is not a secret any more.
    KeyFileNotPrivate(PathBuf),
    /// The directory holds a device key already, perhaps the only copy.
    KeyExists(PathBuf),
    /// The directory belongs to another account.
    OtherAccount(PathBuf),
    Malformed(PathBuf),
}

impl StateDirectory {
    /// The directory a command was given with `--state`.
    pub fn given(path: Option<&str>) -> Result<Self, &'static str> {
        path.map(|path| Self(PathBuf::from(path)))
            .ok_or("this command needs --state <directory>")
    }

    /// Writes the device key of a new claim or enrollment. Never replaces a key: the one
    /// in the file may be the only copy of an enrolled device's.
    pub fn store_device_seed(&self, seed: &[u8; 32]) -> Result<(), StateError> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)
            .map_err(|error| io_error(&self.0, error))?;
        let path = self.0.join(DEVICE_KEY_FILE);
        let hex = Zeroizing::new(hex(seed) + "\n");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut file| {
                file.write_all(hex.as_bytes())?;
                file.sync_all()
            })
            .map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => StateError::KeyExists(path.clone()),
                _ => io_error(&path, error),
            })?;
        self.sync()
    }

    /// Makes the names in the directory durable, so that a key the server
    /// takes after this is still found under its name after a power loss.
    fn sync(&self) -> Result<(), StateError> {
        fs::File::open(&self.0)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| io_error(&self.0, error))
    }

    /// Removes the key of a claim the server refused. Only for a key that
    /// was stored in this run and never accepted anywhere.
    pub fn discard_device_seed(&self) -> Result<(), StateError> {
        let path = self.0.join(DEVICE_KEY_FILE);
        fs::remove_file(&path).map_err(|error| io_error(&path, error))
    }

    /// Refuses a directory that belongs to another account; true when it
    /// is tied to this one, false when it is tied to none yet. `binding`
    /// names the server and the account. One device key in two accounts
    /// would outlive a revocation in either, and the two would share roots.
    pub fn ensure_account(&self, binding: &str) -> Result<bool, StateError> {
        let path = self.0.join(ACCOUNT_FILE);
        match fs::read_to_string(&path) {
            Ok(text) if text.trim_end() == binding => Ok(true),
            // Made, and the writing of the tie cut short.
            Ok(text) if text.trim().is_empty() => Err(StateError::Malformed(path)),
            Ok(_) => Err(StateError::OtherAccount(self.0.clone())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(io_error(&path, error)),
        }
    }

    /// Ties the directory to the account, if nothing tied it yet; a
    /// directory from before the tie is tied by its next use. True when
    /// this call made the tie.
    pub fn bind_account(&self, binding: &str) -> Result<bool, StateError> {
        if self.ensure_account(binding)? {
            return Ok(false);
        }
        let path = self.0.join(ACCOUNT_FILE);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)
            .map_err(|error| io_error(&self.0, error))?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| io_error(&path, error))?;
        if let Err(error) = file
            .write_all(format!("{binding}\n").as_bytes())
            .and_then(|()| file.sync_all())
        {
            // A tie cut short would name no account and refuse every one.
            let _ = fs::remove_file(&path);
            return Err(io_error(&path, error));
        }
        self.sync()?;
        Ok(true)
    }

    /// Takes back a tie whose account never took this directory's key.
    pub fn unbind_account(&self) -> Result<(), StateError> {
        let path = self.0.join(ACCOUNT_FILE);
        fs::remove_file(&path).map_err(|error| io_error(&path, error))?;
        self.sync()
    }

    /// The device key, or `None` in a directory that holds none yet.
    pub fn stored_device_seed(&self) -> Result<Option<Zeroizing<[u8; 32]>>, StateError> {
        match self.device_seed() {
            Err(StateError::Io { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
                Ok(None)
            }
            other => other.map(Some),
        }
    }

    /// Moves a key the server revoked aside, named by its key ID, and frees
    /// the place for a new one. The server never takes a revoked key back;
    /// the file is kept rather than deleted because that verdict is the
    /// server's word.
    pub fn retire_device_seed(&self, key_id: &str) -> Result<PathBuf, StateError> {
        let path = self.0.join(DEVICE_KEY_FILE);
        let retired = self.0.join(format!("{DEVICE_KEY_FILE}.{key_id}.revoked"));
        fs::rename(&path, &retired).map_err(|error| io_error(&path, error))?;
        self.sync()?;
        Ok(retired)
    }

    pub fn device_seed(&self) -> Result<Zeroizing<[u8; 32]>, StateError> {
        let path = self.0.join(DEVICE_KEY_FILE);
        let metadata = fs::metadata(&path).map_err(|error| io_error(&path, error))?;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(StateError::KeyFileNotPrivate(path));
        }
        let text =
            Zeroizing::new(fs::read_to_string(&path).map_err(|error| io_error(&path, error))?);
        let mut seed = Zeroizing::new([0; 32]);
        if !unhex(text.trim_end(), &mut seed[..]) {
            return Err(StateError::Malformed(path));
        }
        Ok(seed)
    }

    /// The root a directory was given when it was first backed up, or a new
    /// one. The same directory is the same root on every run, so its files
    /// keep their history.
    pub fn root_for(&self, directory: &Path) -> Result<RootId, StateError> {
        let directory = fs::canonicalize(directory).map_err(|error| io_error(directory, error))?;
        let path = self.0.join(ROOTS_FILE);
        let known = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(io_error(&path, error)),
        };
        for line in known.lines() {
            let (id, root) = line
                .split_once(' ')
                .ok_or_else(|| StateError::Malformed(path.clone()))?;
            let mut bytes = [0; 16];
            if !unhex(id, &mut bytes) {
                return Err(StateError::Malformed(path));
            }
            if Path::new(root) == directory {
                return Ok(RootId::from_bytes(bytes));
            }
        }
        let Some(directory_text) = directory.to_str().filter(|text| !text.contains('\n')) else {
            return Err(StateError::Malformed(directory));
        };
        let mut id = [0; 16];
        OsRandom.fill(&mut id);
        OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut file| {
                file.write_all(format!("{} {directory_text}\n", hex(&id)).as_bytes())?;
                file.sync_all()
            })
            .map_err(|error| io_error(&path, error))?;
        Ok(RootId::from_bytes(id))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Fills `output` from lowercase hex of exactly its length.
fn unhex(text: &str, output: &mut [u8]) -> bool {
    let digits = text.as_bytes();
    if digits.len() != output.len() * 2 {
        return false;
    }
    let nibble = |digit: u8| match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    };
    for (byte, [high, low]) in output.iter_mut().zip(digits.as_chunks::<2>().0) {
        let (Some(high), Some(low)) = (nibble(*high), nibble(*low)) else {
            return false;
        };
        *byte = high << 4 | low;
    }
    true
}

fn io_error(path: &Path, error: io::Error) -> StateError {
    StateError::Io {
        path: path.to_path_buf(),
        error,
    }
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::KeyFileNotPrivate(path) => write!(
                f,
                "{} can be read by other users; the device key in it is no longer a secret",
                path.display()
            ),
            Self::KeyExists(path) => write!(
                f,
                "{} already holds a device key; use another state directory for a new claim",
                path.display()
            ),
            Self::OtherAccount(path) => write!(
                f,
                "{} belongs to another account; use another state directory for this one",
                path.display()
            ),
            Self::Malformed(path) => write!(f, "{} is not what this tool wrote", path.display()),
        }
    }
}

impl std::error::Error for StateError {}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let mut suffix = [0; 8];
            OsRandom.fill(&mut suffix);
            let path = std::env::temp_dir().join(format!("bakkit-cli-state-{}", hex(&suffix)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_device_key_is_private_written_once_and_read_back() {
        let scratch = Scratch::new();
        let state = StateDirectory(scratch.0.join("state"));
        state.store_device_seed(&[0xa7; 32]).unwrap();
        assert_eq!(*state.device_seed().unwrap(), [0xa7; 32]);
        let path = scratch.0.join("state").join(DEVICE_KEY_FILE);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        assert!(matches!(
            state.store_device_seed(&[0xb8; 32]),
            Err(StateError::KeyExists(_))
        ));
        assert_eq!(*state.device_seed().unwrap(), [0xa7; 32]);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            state.device_seed(),
            Err(StateError::KeyFileNotPrivate(_))
        ));

        // After a refused claim the place is free for the next one.
        state.discard_device_seed().unwrap();
        state.store_device_seed(&[0xb8; 32]).unwrap();
        assert_eq!(*state.device_seed().unwrap(), [0xb8; 32]);
    }

    #[test]
    fn a_directory_belongs_to_one_account() {
        let scratch = Scratch::new();
        let state = StateDirectory(scratch.0.join("state"));
        assert!(!state.ensure_account("server account-a").unwrap());
        assert!(state.bind_account("server account-a").unwrap());
        assert!(state.ensure_account("server account-a").unwrap());
        assert!(!state.bind_account("server account-a").unwrap());
        assert!(matches!(
            state.ensure_account("server account-b"),
            Err(StateError::OtherAccount(_))
        ));
        assert!(matches!(
            state.bind_account("server account-b"),
            Err(StateError::OtherAccount(_))
        ));
        assert_eq!(
            fs::read_to_string(scratch.0.join("state/account")).unwrap(),
            "server account-a\n"
        );
        state.unbind_account().unwrap();
        assert!(state.bind_account("server account-b").unwrap());
    }

    #[test]
    fn a_revoked_key_is_kept_aside_and_its_place_taken_by_a_new_one() {
        let scratch = Scratch::new();
        let state = StateDirectory(scratch.0.join("state"));
        assert!(state.stored_device_seed().unwrap().is_none());
        state.store_device_seed(&[0xa7; 32]).unwrap();
        assert_eq!(*state.stored_device_seed().unwrap().unwrap(), [0xa7; 32]);

        let retired = state.retire_device_seed("00ff").unwrap();
        assert_eq!(retired, scratch.0.join("state/device-key.00ff.revoked"));
        assert!(state.stored_device_seed().unwrap().is_none());
        state.store_device_seed(&[0xb8; 32]).unwrap();
        assert_eq!(*state.device_seed().unwrap(), [0xb8; 32]);
        assert_eq!(
            fs::read_to_string(retired).unwrap(),
            hex(&[0xa7; 32]) + "\n"
        );
    }

    #[test]
    fn a_directory_keeps_its_root_and_another_gets_its_own() {
        let scratch = Scratch::new();
        let state = StateDirectory(scratch.0.clone());
        let (first, second) = (scratch.0.join("a"), scratch.0.join("b"));
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();

        let root = state.root_for(&first).unwrap();
        assert_eq!(state.root_for(&first).unwrap(), root);
        assert_eq!(state.root_for(&first.join("../a")).unwrap(), root);
        assert_ne!(state.root_for(&second).unwrap(), root);
        assert!(matches!(
            state.root_for(&scratch.0.join("missing")),
            Err(StateError::Io { .. })
        ));
    }
}
