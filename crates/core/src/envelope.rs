// SPDX-License-Identifier: AGPL-3.0-or-later
//! The recovery envelope (ADR 0007, section 8): the repository secrets,
//! encrypted under a key derived from the recovery secret with Argon2id.
//!
//! The envelope is public by design: anyone who knows the account can fetch
//! it, and the threat model assumes it leaks. Its protection is the 256 bits
//! of the recovery secret. Argon2id only raises the cost of a guess.

use std::fmt;

use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroizing;

use crate::aead::{self, KEY_LEN, NONCE_LEN, TAG_LEN};
use crate::encoding::Writer;
use crate::ids::{AccountId, RepositoryId};
use crate::phrase::RecoverySecret;
use crate::random::{self, RandomSource};
use crate::secrets::{RepositorySecrets, SECRETS_LEN};

const FORMAT: u32 = 1;
const MAGIC: &[u8; 4] = b"BKE1";
const KDF_ARGON2ID_V13: u8 = 1;
const SALT_LEN: usize = 16;
const HEADER_LEN: usize = MAGIC.len() + 1 + 4 + 4 + 4 + SALT_LEN + NONCE_LEN;

/// An envelope always has exactly this many bytes.
pub const ENVELOPE_LEN: usize = HEADER_LEN + SECRETS_LEN + TAG_LEN;

/// Argon2id cost parameters, stored in the envelope and authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl KdfParams {
    /// Profile for new envelopes: 64 MiB, 3 iterations, one lane.
    pub const RECOMMENDED: Self = Self {
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 1,
    };

    /// Weakest parameters a reader accepts: below this an envelope is not
    /// treated as protected at all.
    pub const MINIMUM: Self = Self {
        memory_kib: 19 * 1024,
        iterations: 1,
        parallelism: 1,
    };

    /// Strongest parameters a reader accepts. An envelope asking for more is
    /// refused before any memory is allocated for it, so a hostile server
    /// cannot make a client allocate what it likes.
    pub const MAXIMUM: Self = Self {
        memory_kib: 256 * 1024,
        iterations: 10,
        parallelism: 4,
    };

    fn in_accepted_range(self) -> bool {
        (Self::MINIMUM.memory_kib..=Self::MAXIMUM.memory_kib).contains(&self.memory_kib)
            && (Self::MINIMUM.iterations..=Self::MAXIMUM.iterations).contains(&self.iterations)
            && (Self::MINIMUM.parallelism..=Self::MAXIMUM.parallelism).contains(&self.parallelism)
    }
}

/// What an envelope is bound to. An envelope presented for another account,
/// repository or epoch does not open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeBinding {
    pub account_id: AccountId,
    pub repository_id: RepositoryId,
    pub epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeError {
    Malformed(&'static str),
    UnsupportedKdf,
    /// The cost parameters are outside [`KdfParams::MINIMUM`] to
    /// [`KdfParams::MAXIMUM`]. Checked before the KDF runs.
    KdfParamsOutOfRange,
    /// This device could not provide the memory the key derivation needs.
    /// The envelope may be fine and open elsewhere.
    OutOfMemory,
    /// Wrong recovery words, wrong account, repository or epoch, or altered
    /// bytes. These are deliberately indistinguishable.
    Authentication,
}

/// Encrypts the repository secrets for the server to hold. Every call uses a
/// fresh salt and nonce, so the derived key encrypts exactly one envelope.
pub fn seal_envelope(
    recovery: &RecoverySecret,
    binding: &EnvelopeBinding,
    secrets: &RepositorySecrets,
    params: KdfParams,
    random: &mut dyn RandomSource,
) -> Result<Vec<u8>, EnvelopeError> {
    if !params.in_accepted_range() {
        return Err(EnvelopeError::KdfParamsOutOfRange);
    }
    let salt: [u8; SALT_LEN] = random::array(random);
    let nonce: [u8; NONCE_LEN] = random::array(random);
    let key = derive_key(recovery, &salt, params)?;
    let body = aead::encrypt(
        &key,
        &nonce,
        &aad(binding, params, &salt),
        &secrets.to_bytes()[..],
    );

    let mut envelope = Vec::with_capacity(ENVELOPE_LEN);
    envelope.extend_from_slice(MAGIC);
    envelope.push(KDF_ARGON2ID_V13);
    envelope.extend_from_slice(&params.memory_kib.to_be_bytes());
    envelope.extend_from_slice(&params.iterations.to_be_bytes());
    envelope.extend_from_slice(&params.parallelism.to_be_bytes());
    envelope.extend_from_slice(&salt);
    envelope.extend_from_slice(&nonce);
    envelope.extend_from_slice(&body);
    debug_assert_eq!(envelope.len(), ENVELOPE_LEN);
    Ok(envelope)
}

/// Decrypts an envelope. Length, magic, KDF identifier and cost bounds are
/// checked first; the expensive KDF runs only for an envelope that passed.
pub fn open_envelope(
    recovery: &RecoverySecret,
    binding: &EnvelopeBinding,
    envelope: &[u8],
) -> Result<RepositorySecrets, EnvelopeError> {
    let params = read_kdf_params(envelope)?;
    let salt: [u8; SALT_LEN] = envelope[17..17 + SALT_LEN]
        .try_into()
        .expect("sixteen bytes");
    let nonce: [u8; NONCE_LEN] = envelope[33..HEADER_LEN].try_into().expect("twelve bytes");

    let key = derive_key(recovery, &salt, params)?;
    let plaintext = Zeroizing::new(
        aead::decrypt(
            &key,
            &nonce,
            &aad(binding, params, &salt),
            &envelope[HEADER_LEN..],
        )
        .map_err(|_| EnvelopeError::Authentication)?,
    );
    let bytes: &[u8; SECRETS_LEN] = plaintext
        .as_slice()
        .try_into()
        .map_err(|_| EnvelopeError::Malformed("secrets have the wrong length"))?;
    Ok(RepositorySecrets::from_bytes(bytes))
}

/// The cost an envelope asks for, validated, without running the KDF. A
/// client can show "this will take a moment" or refuse up front.
pub fn read_kdf_params(envelope: &[u8]) -> Result<KdfParams, EnvelopeError> {
    if envelope.len() != ENVELOPE_LEN {
        return Err(EnvelopeError::Malformed("wrong length"));
    }
    if &envelope[..4] != MAGIC {
        return Err(EnvelopeError::Malformed("wrong magic"));
    }
    if envelope[4] != KDF_ARGON2ID_V13 {
        return Err(EnvelopeError::UnsupportedKdf);
    }
    let field = |offset: usize| {
        u32::from_be_bytes(envelope[offset..offset + 4].try_into().expect("four bytes"))
    };
    let params = KdfParams {
        memory_kib: field(5),
        iterations: field(9),
        parallelism: field(13),
    };
    if !params.in_accepted_range() {
        return Err(EnvelopeError::KdfParamsOutOfRange);
    }
    Ok(params)
}

fn derive_key(
    recovery: &RecoverySecret,
    salt: &[u8; SALT_LEN],
    params: KdfParams,
) -> Result<Zeroizing<[u8; KEY_LEN]>, EnvelopeError> {
    debug_assert!(
        params.in_accepted_range(),
        "callers validate the cost before deriving"
    );
    let argon2_params = Params::new(
        params.memory_kib,
        params.iterations,
        params.parallelism,
        Some(KEY_LEN),
    )
    .map_err(|_| EnvelopeError::KdfParamsOutOfRange)?;
    let mut key = Zeroizing::new([0; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, argon2_params)
        .hash_password_into(recovery.entropy(), salt, &mut key[..])
        .map_err(|error| match error {
            argon2::Error::OutOfMemory => EnvelopeError::OutOfMemory,
            _ => EnvelopeError::KdfParamsOutOfRange,
        })?;
    Ok(key)
}

fn aad(binding: &EnvelopeBinding, params: KdfParams, salt: &[u8; SALT_LEN]) -> Vec<u8> {
    Writer::new("bakkit/v1/envelope-aad")
        .u32(FORMAT)
        .fixed(binding.account_id.as_bytes())
        .fixed(binding.repository_id.as_bytes())
        .u64(binding.epoch)
        .u8(KDF_ARGON2ID_V13)
        .u32(params.memory_kib)
        .u32(params.iterations)
        .u32(params.parallelism)
        .fixed(salt)
        .finish()
}

impl fmt::Display for EnvelopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(what) => write!(f, "not a valid recovery envelope: {what}"),
            Self::UnsupportedKdf => {
                f.write_str("the recovery envelope uses an unsupported key derivation")
            }
            Self::KdfParamsOutOfRange => {
                f.write_str("the recovery envelope asks for an unacceptable key derivation cost")
            }
            Self::OutOfMemory => {
                f.write_str("this device lacks the memory to unlock with recovery words")
            }
            Self::Authentication => f.write_str(
                "the recovery words do not open this envelope, or the envelope was altered",
            ),
        }
    }
}

impl std::error::Error for EnvelopeError {}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::object::Repository;
    use crate::object::testing::{ACCOUNT, REPOSITORY, secrets};
    use crate::random::OsRandom;
    use crate::random::testing::CountingRandom;

    const BINDING: EnvelopeBinding = EnvelopeBinding {
        account_id: ACCOUNT,
        repository_id: REPOSITORY,
        epoch: 1,
    };

    fn recovery(fill: u8) -> RecoverySecret {
        RecoverySecret::from_entropy([fill; 32])
    }

    /// Sealed with the cheapest accepted cost so the suite stays fast.
    fn sealed() -> Vec<u8> {
        seal_envelope(
            &recovery(1),
            &BINDING,
            &secrets(),
            KdfParams::MINIMUM,
            &mut OsRandom,
        )
        .unwrap()
    }

    fn with_params(envelope: &[u8], params: KdfParams) -> Vec<u8> {
        let mut altered = envelope.to_vec();
        altered[5..9].copy_from_slice(&params.memory_kib.to_be_bytes());
        altered[9..13].copy_from_slice(&params.iterations.to_be_bytes());
        altered[13..17].copy_from_slice(&params.parallelism.to_be_bytes());
        altered
    }

    #[test]
    fn envelope_round_trips_with_the_recommended_cost() {
        let envelope = seal_envelope(
            &recovery(1),
            &BINDING,
            &secrets(),
            KdfParams::RECOMMENDED,
            &mut OsRandom,
        )
        .unwrap();
        assert_eq!(envelope.len(), ENVELOPE_LEN);
        assert_eq!(ENVELOPE_LEN, 189);
        assert_eq!(
            read_kdf_params(&envelope),
            Ok(KdfParams {
                memory_kib: 65536,
                iterations: 3,
                parallelism: 1
            })
        );
        assert_eq!(
            open_envelope(&recovery(1), &BINDING, &envelope).unwrap(),
            secrets()
        );
    }

    #[test]
    fn each_seal_uses_a_fresh_salt_and_nonce() {
        let (first, second) = (sealed(), sealed());
        assert_ne!(first[17..33], second[17..33], "salt");
        assert_ne!(first[33..45], second[33..45], "nonce");
        assert_ne!(first[45..], second[45..], "ciphertext");
    }

    /// C02: other valid recovery words fail authentication. They do not
    /// yield an empty or new set of secrets.
    #[test]
    fn another_recovery_secret_does_not_open_the_envelope() {
        let envelope = sealed();
        assert_eq!(
            open_envelope(&recovery(2), &BINDING, &envelope).unwrap_err(),
            EnvelopeError::Authentication
        );
        assert_eq!(
            open_envelope(&recovery(1), &BINDING, &envelope).unwrap(),
            secrets()
        );
    }

    /// C04 for the envelope: bound to account, repository and epoch.
    #[test]
    fn the_envelope_opens_only_for_its_account_repository_and_epoch() {
        let envelope = sealed();
        let other_account = EnvelopeBinding {
            account_id: AccountId::from_bytes([9; 16]),
            ..BINDING
        };
        let other_repository = EnvelopeBinding {
            repository_id: RepositoryId::from_bytes([9; 16]),
            ..BINDING
        };
        let other_epoch = EnvelopeBinding {
            epoch: 2,
            ..BINDING
        };
        for binding in [other_account, other_repository, other_epoch] {
            assert_eq!(
                open_envelope(&recovery(1), &binding, &envelope).unwrap_err(),
                EnvelopeError::Authentication
            );
        }
    }

    /// C03: a flipped bit in any part of the envelope is rejected.
    #[test]
    fn a_flipped_bit_in_any_field_is_rejected() {
        let envelope = sealed();
        // One position per field: salt, nonce, first and last ciphertext byte, first and last tag byte.
        for position in [17, 32, 33, 44, 45, 172, 173, 188] {
            let mut altered = envelope.clone();
            altered[position] ^= 0x01;
            assert_eq!(
                open_envelope(&recovery(1), &BINDING, &altered).unwrap_err(),
                EnvelopeError::Authentication,
                "byte {position}"
            );
        }
    }

    /// The cost parameters are authenticated: an in-range change (a
    /// downgrade attempt included) cannot produce the right key.
    #[test]
    fn changed_cost_parameters_within_range_fail_authentication() {
        let envelope = seal_envelope(
            &recovery(1),
            &BINDING,
            &secrets(),
            KdfParams {
                memory_kib: 20 * 1024,
                iterations: 2,
                parallelism: 1,
            },
            &mut OsRandom,
        )
        .unwrap();
        for params in [
            KdfParams {
                memory_kib: 19 * 1024,
                iterations: 2,
                parallelism: 1,
            },
            KdfParams {
                memory_kib: 20 * 1024,
                iterations: 1,
                parallelism: 1,
            },
            KdfParams {
                memory_kib: 20 * 1024,
                iterations: 2,
                parallelism: 2,
            },
        ] {
            assert_eq!(
                open_envelope(&recovery(1), &BINDING, &with_params(&envelope, params)).unwrap_err(),
                EnvelopeError::Authentication
            );
        }
    }

    /// C05: hostile cost parameters are refused before the KDF runs or
    /// allocates. One terabyte of memory or four billion iterations would
    /// not return within the time limit asserted here.
    #[test]
    fn out_of_range_cost_parameters_are_refused_before_any_work() {
        let envelope = sealed();
        let hostile = [
            KdfParams {
                memory_kib: 1 << 30,
                ..KdfParams::MINIMUM
            }, // 1 TiB
            KdfParams {
                memory_kib: u32::MAX,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                memory_kib: 256 * 1024 + 1,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                memory_kib: 19 * 1024 - 1,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                memory_kib: 0,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                iterations: 0,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                iterations: 11,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                iterations: u32::MAX,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                parallelism: 0,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                parallelism: 5,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                parallelism: u32::MAX,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                memory_kib: u32::MAX,
                iterations: u32::MAX,
                parallelism: u32::MAX,
            },
        ];
        let started = Instant::now();
        for params in hostile {
            let altered = with_params(&envelope, params);
            assert_eq!(
                read_kdf_params(&altered),
                Err(EnvelopeError::KdfParamsOutOfRange),
                "{params:?}"
            );
            assert_eq!(
                open_envelope(&recovery(1), &BINDING, &altered).unwrap_err(),
                EnvelopeError::KdfParamsOutOfRange,
                "{params:?}"
            );
            assert_eq!(
                seal_envelope(&recovery(1), &BINDING, &secrets(), params, &mut OsRandom)
                    .unwrap_err(),
                EnvelopeError::KdfParamsOutOfRange,
                "{params:?}"
            );
        }
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "the KDF ran for a refused envelope"
        );
    }

    #[test]
    fn the_boundary_cost_parameters_are_accepted() {
        let envelope = sealed();
        for params in [
            KdfParams::MINIMUM,
            KdfParams::MAXIMUM,
            KdfParams::RECOMMENDED,
        ] {
            assert_eq!(read_kdf_params(&with_params(&envelope, params)), Ok(params));
        }
    }

    #[test]
    fn wrong_length_magic_and_kdf_are_refused() {
        let envelope = sealed();
        for length in [0, 1, ENVELOPE_LEN - 1] {
            assert_eq!(
                open_envelope(&recovery(1), &BINDING, &envelope[..length]).unwrap_err(),
                EnvelopeError::Malformed("wrong length")
            );
        }
        let mut longer = envelope.clone();
        longer.push(0);
        assert_eq!(
            open_envelope(&recovery(1), &BINDING, &longer).unwrap_err(),
            EnvelopeError::Malformed("wrong length")
        );

        let mut other_magic = envelope.clone();
        other_magic[3] = b'2';
        assert_eq!(
            open_envelope(&recovery(1), &BINDING, &other_magic).unwrap_err(),
            EnvelopeError::Malformed("wrong magic")
        );

        let mut other_kdf = envelope.clone();
        other_kdf[4] = 2;
        assert_eq!(
            open_envelope(&recovery(1), &BINDING, &other_kdf).unwrap_err(),
            EnvelopeError::UnsupportedKdf
        );
    }

    /// C09: changing the phrase rewraps the same secrets. Data sealed before
    /// stays as it is and opens with the secrets from the new envelope. A
    /// copy of the old envelope with the old phrase still opens: rewrapping
    /// does not revoke anything.
    #[test]
    fn rewrapping_keeps_the_secrets_and_does_not_revoke_the_old_envelope() {
        let old_envelope = sealed();
        let before = open_envelope(&recovery(1), &BINDING, &old_envelope).unwrap();
        let (chunk_id, blob) = Repository::new(ACCOUNT, REPOSITORY, &before)
            .seal_chunk(b"backed up earlier")
            .unwrap();

        let new_envelope = seal_envelope(
            &recovery(7),
            &BINDING,
            &before,
            KdfParams::MINIMUM,
            &mut OsRandom,
        )
        .unwrap();
        assert_ne!(new_envelope, old_envelope);

        let after = open_envelope(&recovery(7), &BINDING, &new_envelope).unwrap();
        assert_eq!(after, before);
        assert_eq!(
            Repository::new(ACCOUNT, REPOSITORY, &after)
                .open_chunk(chunk_id, &blob)
                .unwrap(),
            b"backed up earlier"
        );

        assert_eq!(
            open_envelope(&recovery(1), &BINDING, &new_envelope).unwrap_err(),
            EnvelopeError::Authentication
        );
        assert_eq!(
            open_envelope(&recovery(1), &BINDING, &old_envelope).unwrap(),
            before
        );
    }

    /// C12 at envelope level: the envelope bytes contain none of the secrets
    /// and nothing of the recovery secret.
    #[test]
    fn the_envelope_contains_no_secret_in_the_clear() {
        let recovery =
            RecoverySecret::from_entropy(std::array::from_fn(|index| 0xc0 ^ index as u8));
        let envelope = seal_envelope(
            &recovery,
            &BINDING,
            &secrets(),
            KdfParams::MINIMUM,
            &mut OsRandom,
        )
        .unwrap();
        let contains = |needle: &[u8]| {
            envelope
                .windows(needle.len())
                .any(|window| window == needle)
        };
        for secret in secrets().to_bytes().chunks(32) {
            assert!(!contains(&secret[..8]), "a repository secret is visible");
        }
        assert!(
            !contains(&recovery.entropy()[..8]),
            "the recovery secret is visible"
        );
    }

    #[test]
    fn sealing_is_reproducible_with_a_fixed_random_source() {
        let seal = || {
            seal_envelope(
                &recovery(1),
                &BINDING,
                &secrets(),
                KdfParams::MINIMUM,
                &mut CountingRandom(0x40),
            )
            .unwrap()
        };
        let envelope = seal();
        assert_eq!(envelope, seal());
        assert_eq!(
            envelope[17..33],
            std::array::from_fn::<u8, 16, _>(|index| 0x40 + index as u8),
            "salt"
        );
        assert_eq!(
            envelope[33..45],
            std::array::from_fn::<u8, 12, _>(|index| 0x50 + index as u8),
            "nonce"
        );
    }
}
