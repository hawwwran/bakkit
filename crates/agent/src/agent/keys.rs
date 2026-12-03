// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where the agent keeps its files, and the device's keys among them
//! (ADR 0011, sections 3 and 4).
//!
//! The keys are in the vault file and open only with the secret the
//! desktop's keyring hands out. There is no other way in: when the keyring
//! is locked or missing, the agent has no keys, and nothing in the state
//! directory holds one in a form that opens without it.

use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use bakkit_core::{
    AccountId, DeviceKeys, OsRandom, RepositoryId, VaultBinding, VaultError, open_vault, seal_vault,
};
use bakkit_protocol::Hex;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::local_state::{LocalState, StateError};

/// The agent's directories. Both are private to the user (mode 0700).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateDir {
    state: PathBuf,
    runtime: PathBuf,
}

impl StateDir {
    /// `state` keeps what survives a restart; `runtime` holds the control
    /// socket and may be emptied at logout.
    pub fn at(state: impl Into<PathBuf>, runtime: impl Into<PathBuf>) -> Self {
        Self {
            state: state.into(),
            runtime: runtime.into(),
        }
    }

    /// `$XDG_STATE_HOME/bakkit` and `$XDG_RUNTIME_DIR/bakkit`, with the
    /// defaults of the XDG specification. Without a runtime directory the
    /// socket goes below the state directory.
    pub fn from_environment() -> Option<Self> {
        let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        let state = match variable("XDG_STATE_HOME") {
            Some(directory) => PathBuf::from(directory),
            None => PathBuf::from(variable("HOME")?).join(".local/state"),
        }
        .join("bakkit");
        let runtime = match variable("XDG_RUNTIME_DIR") {
            Some(directory) => PathBuf::from(directory).join("bakkit"),
            None => state.join("run"),
        };
        Some(Self { state, runtime })
    }

    pub(crate) fn create(&self) -> io::Result<()> {
        for directory in [&self.state, &self.runtime, &self.spool()] {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.state
    }

    pub(crate) fn database(&self) -> PathBuf {
        self.state.join("agent.db")
    }

    pub(crate) fn vault(&self) -> PathBuf {
        self.state.join("vault")
    }

    pub(crate) fn spool(&self) -> PathBuf {
        self.state.join("spool")
    }

    pub(crate) fn lock(&self) -> PathBuf {
        self.state.join("lock")
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.runtime.join("agent.sock")
    }

    /// What no root may contain as a root and no walk enters.
    pub(crate) fn own_directories(&self) -> Vec<PathBuf> {
        [&self.state, &self.runtime]
            .into_iter()
            .map(|directory| {
                directory
                    .canonicalize()
                    .unwrap_or_else(|_| directory.clone())
            })
            .collect()
    }
}

/// Why the keyring gave no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoSecret {
    /// There is a keyring and it is locked, or the user declined.
    Locked,
    /// No keyring service answers in this session.
    Unavailable(String),
}

/// The desktop's keyring as the agent sees it: one secret that belongs to
/// this application, the same at every call.
pub trait SecretSource: Send {
    fn secret(&self) -> Result<Zeroizing<Vec<u8>>, NoSecret>;
}

/// Which account and repository this device backs up to, and where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub server_url: String,
    pub allow_loopback_http: bool,
    /// The server's identity when the device was set up (`srv_...`).
    pub server_id: String,
    pub alias: String,
    pub account_id: Hex<16>,
    pub repository_id: Hex<16>,
    pub epoch: u64,
}

impl AccountRecord {
    pub(crate) fn load(state: &LocalState) -> Result<Option<Self>, StateError> {
        Ok(state
            .text("account")?
            .and_then(|text| serde_json::from_str(&text).ok()))
    }

    pub(crate) fn store(&self, state: &LocalState) -> Result<(), StateError> {
        let text = serde_json::to_string(self).expect("the record has no map keys that can fail");
        state.set_text("account", &text)
    }

    pub(crate) fn binding(&self) -> VaultBinding {
        VaultBinding {
            account_id: AccountId::from_bytes(self.account_id.0),
            repository_id: RepositoryId::from_bytes(self.repository_id.0),
        }
    }
}

#[derive(Debug)]
pub enum KeyError {
    Keyring(NoSecret),
    /// The device was set up and its vault file is gone.
    NoVault,
    Vault(VaultError),
    Io {
        path: PathBuf,
        error: io::Error,
    },
}

/// The bytes of a vault that [`store_keys`] replaced.
pub(crate) struct ReplacedVault(Vec<u8>);

/// Seals the device's keys under the keyring's secret and puts the vault
/// in place of an older one. Returns the older one, if there was one.
pub(crate) fn store_keys(
    directory: &StateDir,
    secrets: &dyn SecretSource,
    binding: &VaultBinding,
    keys: &DeviceKeys,
) -> Result<Option<ReplacedVault>, KeyError> {
    let unlock = secrets.secret().map_err(KeyError::Keyring)?;
    let vault = seal_vault(&unlock, binding, keys, &mut OsRandom).map_err(KeyError::Vault)?;
    let path = directory.vault();
    let replaced = match fs::read(&path) {
        Ok(bytes) => Some(ReplacedVault(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(KeyError::Io { path, error }),
    };
    write_vault(directory, &vault)?;
    Ok(replaced)
}

/// Puts back the vault that was there before [`store_keys`].
pub(crate) fn restore_vault(
    directory: &StateDir,
    replaced: &ReplacedVault,
) -> Result<(), KeyError> {
    write_vault(directory, &replaced.0)
}

fn write_vault(directory: &StateDir, vault: &[u8]) -> Result<(), KeyError> {
    let path = directory.vault();
    let temporary = path.with_extension("new");
    let failed = |path: &Path| {
        let path = path.to_path_buf();
        move |error| KeyError::Io { path, error }
    };
    let _ = fs::remove_file(&temporary);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(failed(&temporary))?;
    file.write_all(vault).map_err(failed(&temporary))?;
    file.sync_all().map_err(failed(&temporary))?;
    fs::rename(&temporary, &path).map_err(failed(&path))?;
    File::open(directory.path())
        .and_then(|handle| handle.sync_all())
        .map_err(failed(directory.path()))
}

pub(crate) fn open_keys(
    directory: &StateDir,
    secrets: &dyn SecretSource,
    binding: &VaultBinding,
) -> Result<DeviceKeys, KeyError> {
    let path = directory.vault();
    let vault = match fs::read(&path) {
        Ok(vault) => vault,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(KeyError::NoVault),
        Err(error) => return Err(KeyError::Io { path, error }),
    };
    let unlock = secrets.secret().map_err(KeyError::Keyring)?;
    open_vault(&unlock, binding, &vault).map_err(KeyError::Vault)
}

impl fmt::Display for NoSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked => f.write_str(
                "the keyring is locked; unlock it (logging in to the desktop usually does). \
                 Bakkit asks again every fifteen minutes, and at once when it is told to \
                 rescan",
            ),
            Self::Unavailable(reason) => write!(
                f,
                "no keyring is available in this session ({reason}); Bakkit keeps its keys \
                 nowhere else"
            ),
        }
    }
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keyring(reason) => write!(f, "{reason}"),
            Self::NoVault => f.write_str(
                "this device's key vault is missing; set the device up again with the \
                 recovery words",
            ),
            Self::Vault(error) => write!(f, "{error}"),
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for KeyError {}

#[cfg(test)]
mod tests {
    use bakkit_core::{AccountId, RepositoryId, RepositorySecrets};

    use super::*;
    use crate::agent::testing::Scratch;

    struct Fixed;

    impl SecretSource for Fixed {
        fn secret(&self) -> Result<Zeroizing<Vec<u8>>, NoSecret> {
            Ok(Zeroizing::new(b"a secret long enough to be one".to_vec()))
        }
    }

    /// A device that is enrolled again gets a new key before the server
    /// has taken it. When the server does not, the key that worked until
    /// then has to be the one in the vault again.
    #[test]
    fn a_vault_that_was_replaced_can_be_put_back() {
        let scratch = Scratch::new("vault");
        let directory = StateDir::at(scratch.directory("state"), scratch.directory("run"));
        let binding = VaultBinding {
            account_id: AccountId::from_bytes([1; 16]),
            repository_id: RepositoryId::from_bytes([2; 16]),
        };
        let secrets = RepositorySecrets::generate(&mut OsRandom);
        let seed_in_vault = || {
            *open_keys(&directory, &Fixed, &binding)
                .unwrap()
                .device_seed()
        };

        let first = store_keys(
            &directory,
            &Fixed,
            &binding,
            &DeviceKeys::new(&[7; 32], &secrets),
        );
        assert!(first.unwrap().is_none());
        let replaced = store_keys(
            &directory,
            &Fixed,
            &binding,
            &DeviceKeys::new(&[8; 32], &secrets),
        )
        .unwrap()
        .expect("there was a vault");
        assert_eq!(seed_in_vault(), [8; 32]);
        restore_vault(&directory, &replaced).unwrap();
        assert_eq!(seed_in_vault(), [7; 32]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
