// SPDX-License-Identifier: AGPL-3.0-or-later
//! What this device may do with the backups besides making them: read.
//! The window lists and restores files through this, with the device's
//! own key from the vault and a session of its own beside the agent's.
//!
//! The device has no key for anything that removes (ADR 0011, section 4),
//! so nothing here can.

use std::fmt;

use bakkit_core::{AccountId, Repository};
use bakkit_protocol::{Credential, Role, Scope};

use super::keys::{self, AccountRecord, KeyError, SecretSource, StateDir};
use crate::account_client::AccountClient;
use crate::connection::Connection;
use crate::http::FetchError;

pub struct DeviceAccess {
    accounts: AccountClient,
    account_id: AccountId,
    credential: Credential,
    repository: Repository,
}

#[derive(Debug)]
pub enum AccessError {
    /// The vault does not open: no keyring, a locked one, another one.
    Keys(KeyError),
    /// The server is not the one the device was set up with, or does not
    /// say who it is.
    Server(String),
}

impl DeviceAccess {
    /// Opens the vault and asks the server who it is. `account` is the
    /// record of a running service ([`super::Service::account`]).
    pub fn open(
        directory: &StateDir,
        secrets: &dyn SecretSource,
        account: &AccountRecord,
    ) -> Result<Self, AccessError> {
        let binding = account.binding();
        let keys = keys::open_keys(directory, secrets, &binding).map_err(AccessError::Keys)?;
        let accounts = super::connect_server(account).map_err(AccessError::Server)?;
        Ok(Self {
            accounts,
            account_id: AccountId::from_bytes(account.account_id.0),
            credential: Credential::from_seed(Role::Device, keys.device_seed()),
            repository: keys.repository(&binding),
        })
    }

    /// Opens a read session and hands it to `work` with the repository's
    /// keys. A server that no longer takes the device's key, or an account
    /// that is closing, answers with a refusal.
    pub fn read<T>(
        &self,
        work: impl FnOnce(&mut Connection<'_>, &Repository) -> T,
    ) -> Result<T, FetchError> {
        let mut connection = Connection::open(
            &self.accounts,
            self.account_id,
            &self.credential,
            Scope::Read,
        )?;
        Ok(work(&mut connection, &self.repository))
    }
}

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keys(error) => write!(f, "{error}"),
            Self::Server(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for AccessError {}
