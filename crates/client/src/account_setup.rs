// SPDX-License-Identifier: AGPL-3.0-or-later
//! Making a repository for an unclaimed account, and getting back into one
//! with nothing but the recovery words.

use std::fmt;

use bakkit_core::{
    AccountId, EnvelopeBinding, EnvelopeError, KdfParams, RandomSource, RecoverySecret,
    RepositoryId, RepositorySecrets, open_envelope, seal_envelope,
};
use bakkit_protocol::{AccountInfo, AccountState, Credential, Role};
use zeroize::Zeroizing;

use crate::account_client::AccountClient;
use crate::http::FetchError;

/// Everything a first claim consists of, made before anything is sent.
///
/// The caller stores it in the device's key store first and sends it second
/// (`AccountClient::submit_claim`). If the answer is lost, sending the same
/// value again returns the first answer; a client that made new keys for a
/// retry would be locked out of the account its first request claimed.
pub struct PendingClaim {
    pub account_id: AccountId,
    pub epoch: u64,
    pub repository_id: RepositoryId,
    pub idempotency_id: [u8; 16],
    pub envelope: Vec<u8>,
    pub secrets: RepositorySecrets,
    pub device_seed: Zeroizing<[u8; 32]>,
}

impl PendingClaim {
    /// New repository secrets, a new device key and the envelope that the
    /// recovery words open, for the account as the lookup described it.
    pub fn prepare(
        account: &AccountInfo,
        recovery: &RecoverySecret,
        random: &mut dyn RandomSource,
    ) -> Result<Self, EnvelopeError> {
        let account_id = AccountId::from_bytes(account.account_id.0);
        let mut repository_id = [0; 16];
        random.fill(&mut repository_id);
        let repository_id = RepositoryId::from_bytes(repository_id);
        let mut idempotency_id = [0; 16];
        random.fill(&mut idempotency_id);
        let mut device_seed = Zeroizing::new([0; 32]);
        random.fill(&mut device_seed[..]);

        let secrets = RepositorySecrets::generate(random);
        let binding = EnvelopeBinding {
            account_id,
            repository_id,
            epoch: account.epoch,
        };
        let envelope = seal_envelope(recovery, &binding, &secrets, KdfParams::RECOMMENDED, random)?;
        Ok(Self {
            account_id,
            epoch: account.epoch,
            repository_id,
            idempotency_id,
            envelope,
            secrets,
            device_seed,
        })
    }

    pub fn device(&self) -> Credential {
        Credential::from_seed(Role::Device, &self.device_seed)
    }

    /// Management, read, device: the order of the claim's three signatures.
    pub(crate) fn credentials(&self) -> [Credential; 3] {
        let (management, read) = envelope_credentials(&self.secrets);
        [management, read, self.device()]
    }
}

impl fmt::Debug for PendingClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "PendingClaim({}, {})",
            self.account_id, self.repository_id
        )
    }
}

/// The two credentials whose seeds are inside the recovery envelope.
pub fn envelope_credentials(secrets: &RepositorySecrets) -> (Credential, Credential) {
    (
        Credential::from_seed(Role::Management, secrets.management_auth_seed()),
        Credential::from_seed(Role::Read, secrets.read_auth_seed()),
    )
}

/// A repository opened with the recovery words alone.
#[derive(Debug)]
pub struct Recovered {
    pub account_id: AccountId,
    pub repository_id: RepositoryId,
    pub epoch: u64,
    pub state: AccountState,
    pub secrets: RepositorySecrets,
}

#[derive(Debug)]
pub enum RecoverError {
    Server(FetchError),
    /// Nobody has claimed this account, so there is nothing to recover.
    NotClaimed,
    /// The account's closure reached its deadline: its data is being
    /// removed or is gone, and the envelope is no longer served.
    Removed(AccountState),
    /// The server's answers contradict each other: the envelope is not for
    /// the repository the lookup named.
    Inconsistent,
    /// The words do not open the envelope, or the envelope was altered.
    Envelope(EnvelopeError),
}

/// Fetches the public envelope of the account behind `alias` and opens it.
/// Needs no device, no stored state and no session.
pub fn recover(
    client: &AccountClient,
    alias: &str,
    recovery: &RecoverySecret,
) -> Result<Recovered, RecoverError> {
    let account = client.lookup(alias).map_err(RecoverError::Server)?;
    if matches!(account.state, AccountState::Purging | AccountState::Closed) {
        return Err(RecoverError::Removed(account.state));
    }
    let Some(repository_id) = account.repository_id else {
        return Err(RecoverError::NotClaimed);
    };
    let account_id = AccountId::from_bytes(account.account_id.0);
    let answer = client.envelope(account_id).map_err(RecoverError::Server)?;
    if answer.repository_id != repository_id || answer.epoch != account.epoch {
        return Err(RecoverError::Inconsistent);
    }
    // The binding is authenticated: an envelope moved here from another
    // account, repository or epoch does not open.
    let binding = EnvelopeBinding {
        account_id,
        repository_id: RepositoryId::from_bytes(repository_id.0),
        epoch: account.epoch,
    };
    let secrets =
        open_envelope(recovery, &binding, &answer.envelope.0).map_err(RecoverError::Envelope)?;
    Ok(Recovered {
        account_id,
        repository_id: binding.repository_id,
        epoch: account.epoch,
        state: account.state,
        secrets,
    })
}

impl fmt::Display for RecoverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(error) => write!(f, "{error}"),
            Self::NotClaimed => f.write_str("this account has not been set up yet"),
            Self::Removed(AccountState::Closed) => {
                f.write_str("this account was closed and its data is removed")
            }
            Self::Removed(_) => f.write_str(
                "this account's closure reached its deadline and its data is being removed; \
                 nothing of it can be read or taken back any more",
            ),
            Self::Inconsistent => {
                f.write_str("the server's answers about this account contradict each other")
            }
            Self::Envelope(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for RecoverError {}
