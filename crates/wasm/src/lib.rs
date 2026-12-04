// SPDX-License-Identifier: AGPL-3.0-or-later
//! Narrow browser bindings over `bakkit-core` and `bakkit-protocol`.
//!
//! The dependency graph of this crate must stay free of desktop crates; the
//! M0 verifier checks that with `cargo tree`.

use wasm_bindgen::prelude::wasm_bindgen;

mod recovery;

pub use recovery::{Piece, Recovery, manage};

#[wasm_bindgen]
pub fn repository_format_version() -> u32 {
    bakkit_core::REPOSITORY_FORMAT_VERSION
}

#[wasm_bindgen]
pub fn api_version() -> u32 {
    bakkit_protocol::API_VERSION
}

/// Seals and opens a throwaway recovery envelope with the cost profile of new
/// envelopes, so the page can time what unlocking will cost on this device
/// before the owner types their words. Two key derivations per call.
#[wasm_bindgen]
pub fn recovery_kdf_round_trip() -> bool {
    use bakkit_core::{
        AccountId, EnvelopeBinding, KdfParams, OsRandom, RecoverySecret, RepositoryId,
        RepositorySecrets, open_envelope, seal_envelope,
    };

    let mut random = OsRandom;
    let recovery = RecoverySecret::generate(&mut random);
    let secrets = RepositorySecrets::generate(&mut random);
    let binding = EnvelopeBinding {
        account_id: AccountId::from_bytes([0; 16]),
        repository_id: RepositoryId::from_bytes([0; 16]),
        epoch: 0,
    };
    seal_envelope(
        &recovery,
        &binding,
        &secrets,
        KdfParams::RECOMMENDED,
        &mut random,
    )
    .and_then(|envelope| open_envelope(&recovery, &binding, &envelope))
    .is_ok()
}
