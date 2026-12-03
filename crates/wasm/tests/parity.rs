// SPDX-License-Identifier: AGPL-3.0-or-later
//! Native and WebAssembly parity: the checks of
//! `crates/core/tests/format_fixtures.rs`, compiled to wasm32 and run in a
//! JavaScript engine. The fixtures are the ones the native build is tested
//! against, so passing here means both builds produce and accept the same
//! bytes, the DEFLATE output and chunk boundaries included.
#![cfg(target_arch = "wasm32")]

#[path = "../../core/tests/support/format_fixtures.rs"]
mod format_fixtures;

use wasm_bindgen_test::wasm_bindgen_test;

const VECTORS: &str = include_str!("../../../fixtures/format-v1/vectors.json");
const RUST_OBJECTS: &str = include_str!("../../../fixtures/format-v1/rust-objects.json");

#[wasm_bindgen_test]
fn reference_vectors_hold_in_webassembly() {
    format_fixtures::check_reference_vectors(VECTORS);
}

#[wasm_bindgen_test]
fn webassembly_seals_the_same_bytes_as_native() {
    assert!(
        format_fixtures::emit_rust_objects() == RUST_OBJECTS,
        "the WebAssembly build seals different bytes than the native build"
    );
    format_fixtures::check_emitted_objects(RUST_OBJECTS);
}

#[wasm_bindgen_test]
fn recovery_words_match_published_vectors_and_round_trip() {
    format_fixtures::check_recovery_words();
}
