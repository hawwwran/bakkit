// SPDX-License-Identifier: AGPL-3.0-or-later
//! The device vault (ADR 0011, section 4): what a device keeps so that it
//! can back up without anyone typing the recovery words, encrypted under a
//! secret the desktop's keyring hands out.
//!
//! A device holds its own signing seed and the two data keys. It does not
//! hold the read seed, the management seed or the recovery secret: whoever
//! takes the device's storage cannot close the account or ask for the
//! removal of a version.

use std::fmt;

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::aead::{self, KEY_LEN, NONCE_LEN, TAG_LEN};
use crate::ids::{AccountId, RepositoryId};
use crate::object::Repository;
use crate::random::{self, RandomSource};
use crate::secrets::{RepositorySecrets, SECRET_LEN};

const MAGIC: &[u8; 4] = b"BKV1";
const SALT_LEN: usize = 16;
const HEADER_LEN: usize = MAGIC.len() + SALT_LEN + NONCE_LEN;
const KEYS_LEN: usize = 3 * SECRET_LEN;
const KEY_INFO: &[u8] = b"bakkit/v1/vault-key";

/// A vault always has exactly this many bytes.
pub const VAULT_LEN: usize = HEADER_LEN + KEYS_LEN + TAG_LEN;

/// The shortest secret a vault is sealed under. The Secret portal hands out
/// 64 random bytes; anything much shorter is not a key.
pub const MIN_UNLOCK_SECRET_LEN: usize = 16;

pub struct DeviceKeys {
    device_seed: Zeroizing<[u8; SECRET_LEN]>,
    content_master: Zeroizing<[u8; SECRET_LEN]>,
    dedup_key: Zeroizing<[u8; SECRET_LEN]>,
}

/// The repository a vault belongs to. Authenticated: a vault copied beside
/// another repository's state does not open there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultBinding {
    pub account_id: AccountId,
    pub repository_id: RepositoryId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    /// Shorter than [`MIN_UNLOCK_SECRET_LEN`].
    UnlockSecretTooShort,
    /// Not a vault of this format.
    Malformed,
    /// Another secret, another repository, or altered bytes. Which of them
    /// cannot be told apart, on purpose.
    WrongSecretOrDamaged,
}

impl DeviceKeys {
    /// The device's part of a repository's secrets, with its signing seed.
    pub fn new(device_seed: &[u8; SECRET_LEN], secrets: &RepositorySecrets) -> Self {
        Self {
            device_seed: Zeroizing::new(*device_seed),
            content_master: secrets.content_master.clone(),
            dedup_key: secrets.dedup_key.clone(),
        }
    }

    /// Ed25519 seed of the device credential.
    pub fn device_seed(&self) -> &[u8; SECRET_LEN] {
        &self.device_seed
    }

    pub fn repository(&self, binding: &VaultBinding) -> Repository {
        Repository::from_data_keys(
            binding.account_id,
            binding.repository_id,
            &self.content_master,
            &self.dedup_key,
        )
    }

    fn to_bytes(&self) -> Zeroizing<[u8; KEYS_LEN]> {
        let mut bytes = Zeroizing::new([0; KEYS_LEN]);
        let parts = [&self.device_seed, &self.content_master, &self.dedup_key];
        for (slot, secret) in bytes.as_chunks_mut::<SECRET_LEN>().0.iter_mut().zip(parts) {
            *slot = **secret;
        }
        bytes
    }

    fn from_bytes(bytes: &[u8]) -> Self {
        let part = |index: usize| {
            let mut secret = Zeroizing::new([0; SECRET_LEN]);
            secret.copy_from_slice(&bytes[index * SECRET_LEN..(index + 1) * SECRET_LEN]);
            secret
        };
        Self {
            device_seed: part(0),
            content_master: part(1),
            dedup_key: part(2),
        }
    }
}

impl fmt::Debug for DeviceKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceKeys(redacted)")
    }
}

/// Every vault gets a salt and so a key of its own: writing the vault again
/// (a device enrolled anew) never reuses a key with another nonce.
pub fn seal_vault(
    unlock_secret: &[u8],
    binding: &VaultBinding,
    keys: &DeviceKeys,
    random: &mut dyn RandomSource,
) -> Result<Vec<u8>, VaultError> {
    let salt: [u8; SALT_LEN] = random::array(random);
    let nonce: [u8; NONCE_LEN] = random::array(random);
    let key = derive_key(unlock_secret, &salt)?;
    let body = aead::encrypt(&key, &nonce, &aad(binding, &salt), &keys.to_bytes()[..]);

    let mut vault = Vec::with_capacity(VAULT_LEN);
    vault.extend_from_slice(MAGIC);
    vault.extend_from_slice(&salt);
    vault.extend_from_slice(&nonce);
    vault.extend_from_slice(&body);
    debug_assert_eq!(vault.len(), VAULT_LEN);
    Ok(vault)
}

pub fn open_vault(
    unlock_secret: &[u8],
    binding: &VaultBinding,
    vault: &[u8],
) -> Result<DeviceKeys, VaultError> {
    if vault.len() != VAULT_LEN || &vault[..MAGIC.len()] != MAGIC {
        return Err(VaultError::Malformed);
    }
    let salt: [u8; SALT_LEN] = vault[MAGIC.len()..MAGIC.len() + SALT_LEN]
        .try_into()
        .expect("sixteen bytes");
    let nonce: [u8; NONCE_LEN] = vault[MAGIC.len() + SALT_LEN..HEADER_LEN]
        .try_into()
        .expect("twelve bytes");
    let key = derive_key(unlock_secret, &salt)?;
    let plain = Zeroizing::new(
        aead::decrypt(&key, &nonce, &aad(binding, &salt), &vault[HEADER_LEN..])
            .map_err(|_| VaultError::WrongSecretOrDamaged)?,
    );
    Ok(DeviceKeys::from_bytes(&plain))
}

fn derive_key(
    unlock_secret: &[u8],
    salt: &[u8; SALT_LEN],
) -> Result<Zeroizing<[u8; KEY_LEN]>, VaultError> {
    if unlock_secret.len() < MIN_UNLOCK_SECRET_LEN {
        return Err(VaultError::UnlockSecretTooShort);
    }
    let mut key = Zeroizing::new([0; KEY_LEN]);
    Hkdf::<Sha256>::new(Some(salt), unlock_secret)
        .expand(KEY_INFO, &mut key[..])
        .expect("32 bytes are within the HKDF-SHA-256 output limit");
    Ok(key)
}

fn aad(binding: &VaultBinding, salt: &[u8; SALT_LEN]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(MAGIC.len() + SALT_LEN + 32);
    aad.extend_from_slice(MAGIC);
    aad.extend_from_slice(salt);
    aad.extend_from_slice(binding.account_id.as_bytes());
    aad.extend_from_slice(binding.repository_id.as_bytes());
    aad
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnlockSecretTooShort => "the keyring's secret is too short to protect keys",
            Self::Malformed => "the key vault is not in a format this version reads",
            Self::WrongSecretOrDamaged => {
                "the key vault does not open: the keyring's secret is another one, \
                 or the vault was altered"
            }
        })
    }
}

impl std::error::Error for VaultError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::testing::CountingRandom;

    const UNLOCK: &[u8] = b"sixty-four random bytes from the portal, here just text";

    fn binding() -> VaultBinding {
        VaultBinding {
            account_id: AccountId::from_bytes([0xa1; 16]),
            repository_id: RepositoryId::from_bytes([0xe3; 16]),
        }
    }

    fn keys() -> (DeviceKeys, RepositorySecrets) {
        let secrets = RepositorySecrets::generate(&mut CountingRandom(1));
        (DeviceKeys::new(&[0x5d; 32], &secrets), secrets)
    }

    #[test]
    fn a_vault_gives_back_the_device_seed_and_a_repository_with_the_same_keys() {
        let (keys, secrets) = keys();
        let vault = seal_vault(UNLOCK, &binding(), &keys, &mut CountingRandom(9)).unwrap();
        assert_eq!(vault.len(), VAULT_LEN);

        let opened = open_vault(UNLOCK, &binding(), &vault).unwrap();
        assert_eq!(opened.device_seed(), &[0x5d; 32]);
        let from_words = Repository::new(binding().account_id, binding().repository_id, &secrets);
        let from_vault = opened.repository(&binding());
        // The same keys: the same content gets the same chunk ID and opens.
        let (id, sealed) = from_words.seal_chunk(b"content").unwrap();
        assert_eq!(from_vault.chunk_id(b"content"), id);
        assert_eq!(from_vault.open_chunk(id, &sealed).unwrap(), b"content");
    }

    #[test]
    fn the_vault_holds_no_secret_in_the_clear_and_none_it_should_not_have() {
        let (keys, secrets) = keys();
        let vault = seal_vault(UNLOCK, &binding(), &keys, &mut CountingRandom(9)).unwrap();
        let contains = |needle: &[u8]| vault.windows(needle.len()).any(|window| window == needle);
        assert!(!contains(&[0x5d; 32]));
        assert!(!contains(&secrets.content_master[..]));
        assert!(!contains(&secrets.dedup_key[..]));
        // Not even encrypted: the plaintext is three secrets long.
        assert_eq!(vault.len() - HEADER_LEN - TAG_LEN, 3 * SECRET_LEN);
        assert!(!format!("{keys:?}").contains("5d"));
    }

    #[test]
    fn another_secret_repository_or_byte_does_not_open_it() {
        let (keys, _) = keys();
        let vault = seal_vault(UNLOCK, &binding(), &keys, &mut CountingRandom(9)).unwrap();
        let refused = |result: Result<DeviceKeys, VaultError>| result.unwrap_err();

        assert_eq!(
            refused(open_vault(
                b"another secret of the portal",
                &binding(),
                &vault
            )),
            VaultError::WrongSecretOrDamaged
        );
        let elsewhere = VaultBinding {
            repository_id: RepositoryId::from_bytes([0xe4; 16]),
            ..binding()
        };
        assert_eq!(
            refused(open_vault(UNLOCK, &elsewhere, &vault)),
            VaultError::WrongSecretOrDamaged
        );
        for index in [4, 20, 32, VAULT_LEN - 1] {
            let mut altered = vault.clone();
            altered[index] ^= 1;
            assert_eq!(
                refused(open_vault(UNLOCK, &binding(), &altered)),
                VaultError::WrongSecretOrDamaged,
                "byte {index}"
            );
        }
        let mut other_format = vault.clone();
        other_format[3] = b'2';
        assert_eq!(
            refused(open_vault(UNLOCK, &binding(), &other_format)),
            VaultError::Malformed
        );
        assert_eq!(
            refused(open_vault(UNLOCK, &binding(), &vault[..VAULT_LEN - 1])),
            VaultError::Malformed
        );
    }

    #[test]
    fn a_secret_too_short_to_be_a_key_seals_nothing() {
        let (keys, _) = keys();
        assert_eq!(
            seal_vault(b"short", &binding(), &keys, &mut CountingRandom(9)).unwrap_err(),
            VaultError::UnlockSecretTooShort
        );
    }

    #[test]
    fn sealing_again_uses_another_key_and_nonce() {
        let (keys, _) = keys();
        let first = seal_vault(UNLOCK, &binding(), &keys, &mut CountingRandom(9)).unwrap();
        let second = seal_vault(UNLOCK, &binding(), &keys, &mut CountingRandom(77)).unwrap();
        assert_ne!(
            first[MAGIC.len()..HEADER_LEN],
            second[MAGIC.len()..HEADER_LEN]
        );
        assert_ne!(first[HEADER_LEN..], second[HEADER_LEN..]);
    }
}
