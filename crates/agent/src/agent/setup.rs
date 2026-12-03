// SPDX-License-Identifier: AGPL-3.0-or-later
//! Setting a device up with the recovery words (ADR 0011, section 5):
//! claiming an account nobody has claimed, or enrolling this device in an
//! account that exists.
//!
//! Either way the vault is written before the server is told about the new
//! device key, so a key the server accepted is never one this device has
//! lost. The words are used here and kept nowhere.

use std::fmt;

use bakkit_core::{DeviceKeys, OsRandom, RandomSource, RecoverySecret, VaultBinding};
use bakkit_protocol::{AccountInfo, AccountState, Credential, Hex, Role};
use zeroize::Zeroizing;

use super::keys::{AccountRecord, KeyError, SecretSource, StateDir, restore_vault, store_keys};
use super::local_state::{LocalState, StateError};
use crate::account_client::AccountClient;
use crate::account_setup::{PendingClaim, RecoverError, envelope_credentials, recover};
use crate::http::FetchError;

/// The server a device is set up for, as the user named it.
#[derive(Clone, Copy)]
pub struct Server<'a> {
    pub accounts: &'a AccountClient,
    pub url: &'a str,
    pub allow_loopback_http: bool,
    pub alias: &'a str,
}

#[derive(Debug)]
pub enum SetupError {
    Io(std::io::Error),
    State(StateError),
    /// Refused before anything was sent: the keys would have nowhere to go.
    Keys(KeyError),
    Server(FetchError),
    Recover(RecoverError),
    /// Somebody claimed the account first.
    AlreadyClaimed,
    /// The account is closing or closed: no device can be added.
    AccountState(AccountState),
    /// This device backs up to another account. Its state directory has to
    /// be removed by the user before it is set up for a new one.
    OtherAccount,
}

/// Claims `account` (as the lookup just described it) with the recovery
/// secret the user wrote down, and makes this device its first device.
pub fn claim_account(
    directory: &StateDir,
    secrets: &dyn SecretSource,
    server: Server<'_>,
    account: &AccountInfo,
    recovery: &RecoverySecret,
) -> Result<(), SetupError> {
    let state = open_state(directory)?;
    let pending = PendingClaim::prepare(account, recovery, &mut OsRandom)
        .map_err(|error| SetupError::Recover(RecoverError::Envelope(error)))?;
    let record = AccountRecord {
        server_url: server.url.to_owned(),
        allow_loopback_http: server.allow_loopback_http,
        server_id: server.accounts.server_id().to_string(),
        alias: server.alias.to_owned(),
        account_id: account.account_id,
        repository_id: Hex(*pending.repository_id.as_bytes()),
        epoch: account.epoch,
    };
    refuse_other_account(&state, &record)?;
    let keys = DeviceKeys::new(&pending.device_seed, &pending.secrets);
    store_keys(directory, secrets, &record.binding(), &keys).map_err(SetupError::Keys)?;
    match server.accounts.submit_claim(&pending) {
        Ok(_) => {}
        Err(error) if error.is_refusal("ACCOUNT_ALREADY_CLAIMED") => {
            return Err(SetupError::AlreadyClaimed);
        }
        Err(error) => return Err(SetupError::Server(error)),
    }
    record.store(&state).map_err(SetupError::State)
}

/// Adds this device to the account the words open. Also the way back for a
/// device whose key was revoked, by a closure that was cancelled or by the
/// owner.
pub fn enroll_device(
    directory: &StateDir,
    secrets: &dyn SecretSource,
    server: Server<'_>,
    recovery: &RecoverySecret,
) -> Result<(), SetupError> {
    let state = open_state(directory)?;
    let recovered =
        recover(server.accounts, server.alias, recovery).map_err(SetupError::Recover)?;
    if recovered.state != AccountState::Active {
        return Err(SetupError::AccountState(recovered.state));
    }
    let record = AccountRecord {
        server_url: server.url.to_owned(),
        allow_loopback_http: server.allow_loopback_http,
        server_id: server.accounts.server_id().to_string(),
        alias: server.alias.to_owned(),
        account_id: Hex(*recovered.account_id.as_bytes()),
        repository_id: Hex(*recovered.repository_id.as_bytes()),
        epoch: recovered.epoch,
    };
    refuse_other_account(&state, &record)?;
    let mut device_seed = Zeroizing::new([0; 32]);
    OsRandom.fill(&mut device_seed[..]);
    let keys = DeviceKeys::new(&device_seed, &recovered.secrets);
    let binding: VaultBinding = record.binding();
    let replaced = store_keys(directory, secrets, &binding, &keys).map_err(SetupError::Keys)?;
    let (management, _) = envelope_credentials(&recovered.secrets);
    let device = Credential::from_seed(Role::Device, &device_seed);
    if let Err(error) =
        server
            .accounts
            .enroll_device(recovered.account_id, &management, device.public_key())
    {
        // The key this device had may be one the server still takes; the
        // new one it has not taken, as far as anyone knows.
        if let Some(replaced) = replaced {
            restore_vault(directory, &replaced).map_err(SetupError::Keys)?;
        }
        return Err(SetupError::Server(error));
    }
    record.store(&state).map_err(SetupError::State)?;
    // Whatever kept the device from backing up before is over.
    state.remove("access").map_err(SetupError::State)
}

fn open_state(directory: &StateDir) -> Result<LocalState, SetupError> {
    directory.create().map_err(SetupError::Io)?;
    LocalState::open(&directory.database()).map_err(SetupError::State)
}

/// The roots, the queue and the record of what was backed up belong to
/// one repository. They are not carried over to another.
fn refuse_other_account(state: &LocalState, record: &AccountRecord) -> Result<(), SetupError> {
    match AccountRecord::load(state).map_err(SetupError::State)? {
        Some(existing)
            if existing.account_id != record.account_id
                || existing.repository_id != record.repository_id
                || existing.server_id != record.server_id =>
        {
            Err(SetupError::OtherAccount)
        }
        _ => Ok(()),
    }
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "the state directory: {error}"),
            Self::State(error) => write!(f, "{error}"),
            Self::Keys(error) => write!(f, "nothing was set up: {error}"),
            Self::Server(error) => write!(f, "{error}"),
            Self::Recover(error) => write!(f, "{error}"),
            Self::AlreadyClaimed => {
                f.write_str("somebody else set this account up in the meantime")
            }
            Self::AccountState(AccountState::ClosurePending) => f.write_str(
                "this account is being closed; cancel the closure before adding a device",
            ),
            Self::AccountState(_) => f.write_str("this account takes no new device"),
            Self::OtherAccount => f.write_str(
                "this device is set up for another account or repository; its state \
                 directory has to be removed before it can be set up for this one",
            ),
        }
    }
}

impl std::error::Error for SetupError {}
