// SPDX-License-Identifier: AGPL-3.0-or-later
//! The core against the committed format v1 fixtures, on the native target.
//! `crates/wasm/tests/parity.rs` runs the same checks inside WebAssembly.

#[path = "support/format_fixtures.rs"]
mod format_fixtures;

use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/format-v1")
        .join(name)
}

/// The independent PHP implementation and this one agree on every byte the
/// format fixes, and this one reads everything the other wrote.
#[test]
fn reference_vectors_from_the_php_implementation_hold() {
    let vectors =
        std::fs::read_to_string(fixture("vectors.json")).expect("vectors.json is readable");
    format_fixtures::check_reference_vectors(&vectors);
}

#[test]
fn recovery_words_match_published_vectors_and_round_trip() {
    format_fixtures::check_recovery_words();
}

/// What the core seals from fixed inputs is the committed fixture, byte for
/// byte. `BAKKIT_WRITE_FIXTURES=1` rewrites the fixture instead; a diff in
/// it is a change of the format or of an encoder and needs a reason.
#[test]
fn sealed_objects_are_the_committed_fixture() {
    let emitted = format_fixtures::emit_rust_objects();
    let path = fixture("rust-objects.json");
    if std::env::var_os("BAKKIT_WRITE_FIXTURES").is_some() {
        std::fs::write(&path, &emitted).expect("the fixture is writable");
    }
    let committed = std::fs::read_to_string(&path).expect("rust-objects.json is readable");
    assert!(
        emitted == committed,
        "the sealed objects differ from fixtures/format-v1/rust-objects.json"
    );
    format_fixtures::check_emitted_objects(&committed);
}
