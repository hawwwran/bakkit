// SPDX-License-Identifier: AGPL-3.0-or-later
//! The recovery secret and its 24-word form (ADR 0007, section 8).
//!
//! The secret is 256 bits from the system CSPRNG. BIP-39 is used for its word
//! encoding and checksum only: there is no passphrase and no seed derivation.
//! The words are always English, whatever the language of the interface.

use std::fmt;

use bip39::{Language, Mnemonic};
use zeroize::Zeroizing;

use crate::random::{self, RandomSource};

pub const RECOVERY_WORD_COUNT: usize = 24;
const ENTROPY_LEN: usize = 32;

/// The owner's recovery secret. Whoever holds it can open the recovery
/// envelope, so it is never logged, never sent anywhere and has no `Display`.
pub struct RecoverySecret(Zeroizing<[u8; ENTROPY_LEN]>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhraseError {
    /// Only ASCII letters and whitespace are accepted.
    InvalidCharacter,
    WordCount {
        found: usize,
    },
    /// 1-based position of a word that is not in the list. The word itself
    /// is left out so that error messages never carry parts of a phrase.
    UnknownWord {
        position: usize,
    },
    Checksum,
}

impl RecoverySecret {
    pub fn generate(random: &mut dyn RandomSource) -> Self {
        Self(Zeroizing::new(random::array(random)))
    }

    pub fn from_entropy(entropy: [u8; ENTROPY_LEN]) -> Self {
        Self(Zeroizing::new(entropy))
    }

    /// The 24 words in order.
    pub fn words(&self) -> Vec<&'static str> {
        Mnemonic::from_entropy_in(Language::English, &self.0[..])
            .expect("32 bytes is a valid BIP-39 entropy length")
            .words()
            .collect()
    }

    /// Accepts the words in any letter case, separated by any ASCII whitespace.
    pub fn parse(input: &str) -> Result<Self, PhraseError> {
        if !input
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || byte.is_ascii_whitespace())
        {
            return Err(PhraseError::InvalidCharacter);
        }
        let normalized = Zeroizing::new(input.to_ascii_lowercase());
        let found = normalized.split_ascii_whitespace().count();
        if found != RECOVERY_WORD_COUNT {
            return Err(PhraseError::WordCount { found });
        }
        let joined = Zeroizing::new(
            normalized
                .split_ascii_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        );
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, &joined).map_err(
            |error| match error {
                bip39::Error::UnknownWord(index) => PhraseError::UnknownWord {
                    position: index + 1,
                },
                bip39::Error::BadWordCount(found) => PhraseError::WordCount { found },
                _ => PhraseError::Checksum,
            },
        )?;
        let (entropy, length) = mnemonic.to_entropy_array();
        debug_assert_eq!(length, ENTROPY_LEN);
        let entropy = Zeroizing::new(entropy);
        let mut secret = Zeroizing::new([0; ENTROPY_LEN]);
        secret.copy_from_slice(&entropy[..ENTROPY_LEN]);
        Ok(Self(secret))
    }

    pub(crate) fn entropy(&self) -> &[u8; ENTROPY_LEN] {
        &self.0
    }
}

impl fmt::Debug for RecoverySecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoverySecret(redacted)")
    }
}

impl fmt::Display for PhraseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCharacter => f.write_str("recovery words contain only the letters a to z"),
            Self::WordCount { found } => write!(
                f,
                "expected {RECOVERY_WORD_COUNT} recovery words, found {found}"
            ),
            Self::UnknownWord { position } => write!(f, "word {position} is not a recovery word"),
            Self::Checksum => f.write_str(
                "the recovery words do not match their checksum; check for a mistyped word",
            ),
        }
    }
}

impl std::error::Error for PhraseError {}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    /// 256-bit vectors published with the BIP-39 reference implementation
    /// (trezor/python-mnemonic, vectors.json): entropy hex, 24 words.
    const PUBLISHED_VECTORS: [(&str, &str); 8] = [
        (
            "0000000000000000000000000000000000000000000000000000000000000000",
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art",
        ),
        (
            "7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f",
            "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title",
        ),
        (
            "8080808080808080808080808080808080808080808080808080808080808080",
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic bless",
        ),
        (
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote",
        ),
        (
            "68a79eaca2324873eacc50cb9c6eca8cc68ea5d936f98787c60c7ebc74e6ce7c",
            "hamster diagram private dutch cause delay private meat slide toddler razor book happy fancy gospel tennis maple dilemma loan word shrug inflict delay length",
        ),
        (
            "9f6a2878b2520799a44ef18bc7df394e7061a224d2c33cd015b157d746869863",
            "panda eyebrow bullet gorilla call smoke muffin taste mesh discover soft ostrich alcohol speed nation flash devote level hobby quick inner drive ghost inside",
        ),
        (
            "066dca1a2bb7e8a1db2832148ce9933eea0f3ac9548d793112d9a95c9407efad",
            "all hour make first leader extend hole alien behind guard gospel lava path output census museum junior mass reopen famous sing advance salt reform",
        ),
        (
            "f585c11aec520db57dd353c69554b21a89b20fb0650966fa0a9d6f74fd989d8f",
            "void come effort suffer camp survey warrior heavy shoot primary clutch crush open amazing screen patrol group space point ten exist slush involve unfold",
        ),
    ];

    fn entropy_from_hex(hex: &str) -> [u8; ENTROPY_LEN] {
        let mut entropy = [0; ENTROPY_LEN];
        for (index, byte) in entropy.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap();
        }
        entropy
    }

    /// C01, published vectors, both directions.
    #[test]
    fn published_bip39_vectors_encode_and_decode() {
        for (entropy_hex, words) in PUBLISHED_VECTORS {
            let entropy = entropy_from_hex(entropy_hex);
            assert_eq!(
                RecoverySecret::from_entropy(entropy).words().join(" "),
                words
            );
            assert_eq!(RecoverySecret::parse(words).unwrap().entropy(), &entropy);
        }
    }

    /// The bundled word list is the pinned BIP-39 English list.
    #[test]
    fn the_word_list_is_the_pinned_english_list() {
        let mut hasher = Sha256::new();
        for word in Language::English.word_list() {
            hasher.update(word.as_bytes());
            hasher.update(b"\n");
        }
        let digest: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            digest,
            "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
        );
    }

    /// C01, randomized entropy round trip.
    #[test]
    fn generated_secrets_round_trip_through_their_words() {
        let mut random = crate::random::OsRandom;
        for _ in 0..200 {
            let secret = RecoverySecret::generate(&mut random);
            let words = secret.words();
            assert_eq!(words.len(), RECOVERY_WORD_COUNT);
            assert_eq!(
                RecoverySecret::parse(&words.join(" ")).unwrap().entropy(),
                secret.entropy()
            );
        }
    }

    /// C01: production randomness is the system CSPRNG, not a fixture.
    #[test]
    fn generated_secrets_differ() {
        let mut random = crate::random::OsRandom;
        let first = RecoverySecret::generate(&mut random);
        let second = RecoverySecret::generate(&mut random);
        assert_ne!(first.entropy(), second.entropy());
        assert_ne!(first.entropy(), &[0; ENTROPY_LEN]);
    }

    #[test]
    fn case_and_whitespace_are_normalized() {
        let (entropy_hex, words) = PUBLISHED_VECTORS[4];
        let messy = format!("  {}\n", words.to_uppercase().replace(' ', " \t\n "));
        assert_eq!(
            RecoverySecret::parse(&messy).unwrap().entropy(),
            &entropy_from_hex(entropy_hex)
        );
    }

    /// C02: a wrong checksum is rejected.
    #[test]
    fn a_changed_word_fails_the_checksum() {
        let words = PUBLISHED_VECTORS[4].1.replacen("hamster", "hammer", 1);
        assert_eq!(
            RecoverySecret::parse(&words).unwrap_err(),
            PhraseError::Checksum
        );
        let swapped = PUBLISHED_VECTORS[4]
            .1
            .replacen("hamster diagram", "diagram hamster", 1);
        assert_eq!(
            RecoverySecret::parse(&swapped).unwrap_err(),
            PhraseError::Checksum
        );
    }

    #[test]
    fn malformed_phrases_are_rejected_with_the_reason() {
        let valid = PUBLISHED_VECTORS[5].1;
        assert_eq!(
            RecoverySecret::parse("").unwrap_err(),
            PhraseError::WordCount { found: 0 }
        );

        let twenty_three = valid.rsplit_once(' ').unwrap().0;
        assert_eq!(
            RecoverySecret::parse(twenty_three).unwrap_err(),
            PhraseError::WordCount { found: 23 }
        );

        // A valid 12-word BIP-39 phrase is still not a 256-bit recovery secret.
        let twelve = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        assert_eq!(
            RecoverySecret::parse(twelve).unwrap_err(),
            PhraseError::WordCount { found: 12 }
        );

        let unknown = valid.replacen("bullet", "bulett", 1);
        assert_eq!(
            RecoverySecret::parse(&unknown).unwrap_err(),
            PhraseError::UnknownWord { position: 3 }
        );

        for invalid in [
            valid.replacen("panda", "pandä", 1),
            valid.replacen(' ', ",", 1),
            format!("{valid} 1"),
        ] {
            assert_eq!(
                RecoverySecret::parse(&invalid).unwrap_err(),
                PhraseError::InvalidCharacter
            );
        }
    }

    #[test]
    fn debug_output_and_errors_do_not_reveal_the_secret() {
        let secret = RecoverySecret::parse(PUBLISHED_VECTORS[5].1).unwrap();
        assert_eq!(format!("{secret:?}"), "RecoverySecret(redacted)");
        let error = RecoverySecret::parse(&PUBLISHED_VECTORS[5].1.replacen("bullet", "bulett", 1))
            .unwrap_err();
        let message = format!("{error} {error:?}");
        assert!(!message.contains("bulett") && !message.contains("panda"));
    }
}
