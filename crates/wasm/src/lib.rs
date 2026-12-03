// SPDX-License-Identifier: AGPL-3.0-or-later
//! Narrow browser bindings over `bakkit-core` and `bakkit-protocol`.
//!
//! The dependency graph of this crate must stay free of desktop crates; the
//! M0 verifier checks that with `cargo tree`.

use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
pub fn repository_format_version() -> u32 {
    bakkit_core::REPOSITORY_FORMAT_VERSION
}

#[wasm_bindgen]
pub fn api_version() -> u32 {
    bakkit_protocol::API_VERSION
}
