// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where random bytes come from. Production code always passes [`OsRandom`];
//! only tests substitute a deterministic source.

/// A source of cryptographically secure random bytes.
pub trait RandomSource {
    fn fill(&mut self, bytes: &mut [u8]);
}

/// The CSPRNG of the operating system, or `crypto.getRandomValues` in a
/// browser.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsRandom;

impl RandomSource for OsRandom {
    /// Panics when the system has no working random source: continuing with
    /// anything else would produce guessable keys.
    fn fill(&mut self, bytes: &mut [u8]) {
        getrandom::fill(bytes).expect("the system random source failed");
    }
}

pub(crate) fn array<const N: usize>(random: &mut dyn RandomSource) -> [u8; N] {
    let mut bytes = [0; N];
    random.fill(&mut bytes);
    bytes
}

#[cfg(test)]
pub(crate) mod testing {
    use super::RandomSource;

    /// Deterministic stand-in for known-answer tests: yields `start`,
    /// `start + 1`, and so on, wrapping at 256. Never used outside tests.
    pub(crate) struct CountingRandom(pub(crate) u8);

    impl RandomSource for CountingRandom {
        fn fill(&mut self, bytes: &mut [u8]) {
            for byte in bytes {
                *byte = self.0;
                self.0 = self.0.wrapping_add(1);
            }
        }
    }
}
