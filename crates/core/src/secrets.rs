// SPDX-License-Identifier: AGPL-3.0-or-later
//! The four client-only secrets of a repository (ADR 0007, section 3). They
//! exist in memory, in the device's key store and inside the recovery
//! envelope, and never anywhere else.

use std::fmt;

use zeroize::Zeroizing;

use crate::random::{self, RandomSource};

pub(crate) const SECRET_LEN: usize = 32;
pub(crate) const SECRETS_LEN: usize = 4 * SECRET_LEN;

pub struct RepositorySecrets {
    pub(crate) content_master: Zeroizing<[u8; SECRET_LEN]>,
    pub(crate) dedup_key: Zeroizing<[u8; SECRET_LEN]>,
    read_auth_seed: Zeroizing<[u8; SECRET_LEN]>,
    management_auth_seed: Zeroizing<[u8; SECRET_LEN]>,
}

impl RepositorySecrets {
    /// Four independent random secrets for a new repository.
    pub fn generate(random: &mut dyn RandomSource) -> Self {
        Self {
            content_master: Zeroizing::new(random::array(random)),
            dedup_key: Zeroizing::new(random::array(random)),
            read_auth_seed: Zeroizing::new(random::array(random)),
            management_auth_seed: Zeroizing::new(random::array(random)),
        }
    }

    /// Ed25519 seed of the browser read credential.
    pub fn read_auth_seed(&self) -> &[u8; SECRET_LEN] {
        &self.read_auth_seed
    }

    /// Ed25519 seed of the recovery-management credential.
    pub fn management_auth_seed(&self) -> &[u8; SECRET_LEN] {
        &self.management_auth_seed
    }

    /// Envelope plaintext: the four secrets in their fixed order.
    pub(crate) fn to_bytes(&self) -> Zeroizing<[u8; SECRETS_LEN]> {
        let mut bytes = Zeroizing::new([0; SECRETS_LEN]);
        let parts = [
            &self.content_master,
            &self.dedup_key,
            &self.read_auth_seed,
            &self.management_auth_seed,
        ];
        for (slot, secret) in bytes.as_chunks_mut::<SECRET_LEN>().0.iter_mut().zip(parts) {
            *slot = **secret;
        }
        bytes
    }

    pub(crate) fn from_bytes(bytes: &[u8; SECRETS_LEN]) -> Self {
        let part = |index: usize| {
            let mut secret = Zeroizing::new([0; SECRET_LEN]);
            secret.copy_from_slice(&bytes[index * SECRET_LEN..(index + 1) * SECRET_LEN]);
            secret
        };
        Self {
            content_master: part(0),
            dedup_key: part(1),
            read_auth_seed: part(2),
            management_auth_seed: part(3),
        }
    }
}

impl fmt::Debug for RepositorySecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RepositorySecrets(redacted)")
    }
}

#[cfg(test)]
impl PartialEq for RepositorySecrets {
    fn eq(&self, other: &Self) -> bool {
        self.to_bytes() == other.to_bytes()
    }
}
