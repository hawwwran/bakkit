// SPDX-License-Identifier: AGPL-3.0-or-later
//! Repository object format, chunking, deduplication, encryption, manifests and
//! restore.
//!
//! This crate builds for native Linux and `wasm32-unknown-unknown`, so it must
//! not depend on GUI, filesystem-watch, HTTP or other platform crates. The
//! browser recovery app and the desktop client share it; neither may carry a
//! second implementation of the format or the cryptography.

/// Version of the on-server repository format this build reads and writes.
/// Versioned separately from the HTTP API (`bakkit_protocol::API_VERSION`).
pub const REPOSITORY_FORMAT_VERSION: u32 = 1;
