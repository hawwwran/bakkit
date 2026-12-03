// SPDX-License-Identifier: AGPL-3.0-or-later
//! Versioned HTTP API types shared by the native client and the browser
//! bindings. The API version here is independent of the repository format
//! version in `bakkit-core`: either can change without the other.

mod capabilities;

pub use capabilities::{Capabilities, Incompatibility, ServerPolicy};

/// Version of the HTTP API this build speaks (`/api/v1/...`).
pub const API_VERSION: u32 = 1;

/// The only request-signature algorithm of API v1.
pub const SIGNATURE_ALGORITHM: &str = "ed25519";
