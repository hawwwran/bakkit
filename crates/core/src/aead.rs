// SPDX-License-Identifier: AGPL-3.0-or-later
//! The single place where AES-256-GCM is invoked.
//!
//! Callers never choose a nonce freely: object encryption derives it from the
//! input (see `object`), and an envelope uses a fresh random one under a key
//! that encrypts nothing else. In test builds every encryption is reported to
//! [`audit`], which fails the test run if a key and nonce ever meet two
//! different inputs.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};

pub(crate) const KEY_LEN: usize = 32;
pub(crate) const NONCE_LEN: usize = 12;
/// The full 128-bit tag; format v1 has no truncated-tag variant.
pub(crate) const TAG_LEN: usize = 16;
/// Largest input of one encryption in format v1, far below the GCM limit.
pub(crate) const MAX_INPUT: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AuthenticationFailed;

/// Returns the ciphertext followed by the tag.
///
/// Panics when `input` exceeds [`MAX_INPUT`]: every caller bounds its input
/// by type before it gets here, so a larger one is a bug, not bad data.
pub(crate) fn encrypt(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    input: &[u8],
) -> Vec<u8> {
    assert!(
        input.len() <= MAX_INPUT,
        "AES-GCM input exceeds the format v1 limit"
    );
    #[cfg(test)]
    audit::record(key, nonce, aad, input);
    Aes256Gcm::new(key.into())
        .encrypt(&Nonce::from(*nonce), Payload { msg: input, aad })
        .expect("AES-GCM encryption cannot fail for an input within the limit")
}

/// `body` is ciphertext followed by the tag. Nothing is returned unless the
/// tag verifies over the ciphertext and `aad`.
pub(crate) fn decrypt(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    body: &[u8],
) -> Result<Vec<u8>, AuthenticationFailed> {
    Aes256Gcm::new(key.into())
        .decrypt(&Nonce::from(*nonce), Payload { msg: body, aad })
        .map_err(|_| AuthenticationFailed)
}

/// Test-build instrumentation of the encryption boundary (acceptance C11).
#[cfg(test)]
pub(crate) mod audit {
    use std::collections::HashMap;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    use sha2::{Digest, Sha256};

    use super::{KEY_LEN, NONCE_LEN};

    /// Everything encrypted under one key during the test run.
    #[derive(Debug, Default, Clone)]
    pub(crate) struct KeyUse {
        /// nonce -> SHA-256 of (aad, input) it was used with
        pub(crate) nonces: HashMap<[u8; NONCE_LEN], [u8; 32]>,
        pub(crate) encryptions: u64,
        pub(crate) largest_input: usize,
    }

    #[derive(Debug, Default)]
    pub(crate) struct Ledger {
        pub(crate) keys: HashMap<[u8; KEY_LEN], KeyUse>,
    }

    impl Ledger {
        /// Err when this key and nonce were already used for another input.
        pub(crate) fn record(
            &mut self,
            key: &[u8; KEY_LEN],
            nonce: &[u8; NONCE_LEN],
            aad: &[u8],
            input: &[u8],
        ) -> Result<(), &'static str> {
            let mut hasher = Sha256::new();
            hasher.update((aad.len() as u64).to_be_bytes());
            hasher.update(aad);
            hasher.update(input);
            let digest: [u8; 32] = hasher.finalize().into();

            let key_use = self.keys.entry(*key).or_default();
            key_use.encryptions += 1;
            key_use.largest_input = key_use.largest_input.max(input.len());
            match key_use.nonces.insert(*nonce, digest) {
                Some(earlier) if earlier != digest => {
                    Err("a key and nonce were reused for a different input")
                }
                _ => Ok(()),
            }
        }
    }

    fn ledger() -> MutexGuard<'static, Ledger> {
        static LEDGER: OnceLock<Mutex<Ledger>> = OnceLock::new();
        // A test that panicked while holding the lock must not hide later reuse.
        LEDGER
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn record(key: &[u8; KEY_LEN], nonce: &[u8; NONCE_LEN], aad: &[u8], input: &[u8]) {
        let outcome = ledger().record(key, nonce, aad, input);
        if let Err(violation) = outcome {
            panic!("{violation}");
        }
    }

    /// Every key used so far in this test process, with its use.
    pub(crate) fn all_keys() -> Vec<KeyUse> {
        ledger().keys.values().cloned().collect()
    }

    /// What has been encrypted under `key` so far in this test process.
    pub(crate) fn key_use(key: &[u8; KEY_LEN]) -> KeyUse {
        ledger().keys.get(key).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::audit::Ledger;
    use super::*;

    const KEY: [u8; KEY_LEN] = [0x11; KEY_LEN];
    const NONCE: [u8; NONCE_LEN] = [0x22; NONCE_LEN];

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    /// Test cases 14 and 16 of the GCM specification (McGrew and Viega),
    /// AES-256 with a 96-bit IV: this code calls the primitive the way its
    /// published vectors expect. Case 13 has the key and nonce of case 14
    /// with another input, which the audit refuses to encrypt.
    #[test]
    fn published_aes_256_gcm_vectors_hold() {
        let cases = [
            (
                "0000000000000000000000000000000000000000000000000000000000000000",
                "000000000000000000000000",
                "",
                "00000000000000000000000000000000",
                "cea7403d4d606b6e074ec5d3baf39d18d0d1c8a799996bf0265b98b5d48ab919",
            ),
            (
                "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308",
                "cafebabefacedbaddecaf888",
                "feedfacedeadbeeffeedfacedeadbeefabaddad2",
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72\
                 1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
                "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa\
                 8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662\
                 76fc6ece0f4e1768cddf8853bb2d551b",
            ),
        ];
        for (key, nonce, aad, plaintext, ciphertext_and_tag) in cases {
            let key: [u8; KEY_LEN] = unhex(key).try_into().unwrap();
            let nonce: [u8; NONCE_LEN] = unhex(nonce).try_into().unwrap();
            let (aad, plaintext, expected) =
                (unhex(aad), unhex(plaintext), unhex(ciphertext_and_tag));
            assert_eq!(encrypt(&key, &nonce, &aad, &plaintext), expected);
            assert_eq!(decrypt(&key, &nonce, &aad, &expected), Ok(plaintext));
        }
    }

    #[test]
    fn decrypt_returns_the_input_and_the_tag_is_128_bits() {
        let body = encrypt(&KEY, &NONCE, b"aad", b"some input");
        assert_eq!(body.len(), b"some input".len() + 16);
        assert_eq!(decrypt(&KEY, &NONCE, b"aad", &body).unwrap(), b"some input");
    }

    /// C03: every single flipped bit of ciphertext or tag is detected, and a
    /// tag shortened by any number of bytes never verifies.
    #[test]
    fn any_flipped_bit_and_any_truncated_tag_fail_authentication() {
        let body = encrypt(&KEY, &NONCE, b"aad", b"some input");
        for bit in 0..body.len() * 8 {
            let mut altered = body.clone();
            altered[bit / 8] ^= 1 << (bit % 8);
            assert_eq!(
                decrypt(&KEY, &NONCE, b"aad", &altered),
                Err(AuthenticationFailed),
                "bit {bit}"
            );
        }
        for kept in 0..body.len() {
            assert_eq!(
                decrypt(&KEY, &NONCE, b"aad", &body[..kept]),
                Err(AuthenticationFailed),
                "{kept} bytes"
            );
        }
    }

    #[test]
    fn other_key_nonce_or_aad_fail_authentication() {
        let body = encrypt(&KEY, &NONCE, b"aad", b"some input");
        assert_eq!(
            decrypt(&[0x12; KEY_LEN], &NONCE, b"aad", &body),
            Err(AuthenticationFailed)
        );
        assert_eq!(
            decrypt(&KEY, &[0x23; NONCE_LEN], b"aad", &body),
            Err(AuthenticationFailed)
        );
        assert_eq!(
            decrypt(&KEY, &NONCE, b"aae", &body),
            Err(AuthenticationFailed)
        );
        assert_eq!(decrypt(&KEY, &NONCE, b"", &body), Err(AuthenticationFailed));
    }

    /// The audit itself: same key and nonce with another input is a violation,
    /// with the same input it is a harmless repeat.
    #[test]
    fn the_audit_ledger_detects_reuse_with_a_different_input() {
        let mut ledger = Ledger::default();
        assert_eq!(ledger.record(&KEY, &NONCE, b"aad", b"first"), Ok(()));
        assert_eq!(ledger.record(&KEY, &NONCE, b"aad", b"first"), Ok(()));
        assert_eq!(
            ledger.record(&KEY, &[0x23; NONCE_LEN], b"aad", b"second"),
            Ok(())
        );
        assert_eq!(
            ledger.record(&[0x12; KEY_LEN], &NONCE, b"aad", b"second"),
            Ok(())
        );
        assert!(ledger.record(&KEY, &NONCE, b"aad", b"second").is_err());
        assert!(
            ledger
                .record(&KEY, &[0x23; NONCE_LEN], b"other aad", b"second")
                .is_err()
        );
        assert_eq!(ledger.keys[&KEY].encryptions, 5);
        assert_eq!(ledger.keys[&KEY].largest_input, 6);
    }
}
