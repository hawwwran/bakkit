// SPDX-License-Identifier: AGPL-3.0-or-later
//! HTTP to the Bakkit server. One place owns timeouts, size limits and the
//! redirect policy, so no caller can loosen them by accident.
//!
//! What sends the bytes depends on where the client runs: the desktop's own
//! HTTP client natively, the browser's inside a worker of the recovery page
//! (ADR 0013). Both give the same [`Transport`] and mean the same by every
//! [`FetchError`].

use std::fmt;
use std::time::Duration;

use bakkit_protocol::{Capabilities, ErrorCode};

use crate::ServerUrl;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::{Monotonic, Transport, TransportError, pause};

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub(crate) use web::{Monotonic, Transport, TransportError, pause};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// For a request or an answer that carries an object: 4 MiB has to get
/// through a slow uplink.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(300);
/// Almost every JSON answer of the API is small; anything larger is not
/// this API. A page of versions is the exception and names its own limit.
const JSON_BODY_LIMIT: u64 = 64 * 1024;

#[derive(Debug)]
pub enum FetchError {
    /// The server answered with a redirect. Redirects are never followed:
    /// sessions and secrets must not reach an origin the user did not choose,
    /// so the user reconnects to the new address explicitly.
    Redirected {
        location: Option<String>,
    },
    /// Not sent: an alias is up to 32 lowercase letters, digits and hyphens.
    InvalidAlias,
    /// The server refused the request with one of the API's stable codes.
    Refused {
        status: u16,
        code: String,
    },
    /// The account or the server has no room for what a plan asked to
    /// reserve. Nothing of that plan was reserved.
    QuotaExceeded {
        required_bytes: u64,
        available_bytes: u64,
    },
    Status(u16),
    Transport(TransportError),
    /// The body was not the JSON this API version defines.
    Malformed(TransportError),
}

/// What an answer that is not a success and not a redirect means. `error`
/// is its body when that was the API's error document.
fn refusal_of(status: u16, error: Option<ErrorCode>) -> FetchError {
    match error {
        Some(ErrorCode {
            required_bytes: Some(required_bytes),
            available_bytes: Some(available_bytes),
            ..
        }) => FetchError::QuotaExceeded {
            required_bytes,
            available_bytes,
        },
        Some(error) => FetchError::Refused {
            status,
            code: error.code,
        },
        None => FetchError::Status(status),
    }
}

/// Reads what the server offers. Sends no account detail and no secret.
pub fn fetch_capabilities(server: &ServerUrl) -> Result<Capabilities, FetchError> {
    Transport::new().get(&server.endpoint("capabilities"), None)
}

impl FetchError {
    /// Whether the server refused with this API error code.
    pub fn is_refusal(&self, expected: &str) -> bool {
        match self {
            Self::Refused { code, .. } => code == expected,
            Self::QuotaExceeded { .. } => expected == "QUOTA_EXCEEDED",
            _ => false,
        }
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Refused { status, .. } | Self::Status(status) => Some(*status),
            Self::QuotaExceeded { .. } => Some(409),
            Self::InvalidAlias
            | Self::Redirected { .. }
            | Self::Transport(_)
            | Self::Malformed(_) => None,
        }
    }
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Redirected {
                location: Some(location),
            } => write!(
                f,
                "the server redirects to {location}; connect to that address explicitly if you trust it"
            ),
            Self::Redirected { location: None } => {
                f.write_str("the server answered with a redirect")
            }
            Self::InvalidAlias => {
                f.write_str("an account name has up to 32 lowercase letters, digits and hyphens")
            }
            Self::Refused { status, code } => {
                write!(
                    f,
                    "the server refused the request: {code} (HTTP status {status})"
                )
            }
            Self::QuotaExceeded {
                required_bytes,
                available_bytes,
            } => write!(
                f,
                "the backup storage is full: {required_bytes} bytes were needed and {available_bytes} are available; nothing already backed up was removed"
            ),
            Self::Status(status) => write!(f, "the server answered with HTTP status {status}"),
            Self::Transport(error) => write!(f, "could not reach the server: {error}"),
            Self::Malformed(error) => write!(
                f,
                "the server's answer is not a Bakkit API response: {error}"
            ),
        }
    }
}

impl std::error::Error for FetchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) | Self::Malformed(error) => Some(error),
            Self::InvalidAlias
            | Self::Redirected { .. }
            | Self::Refused { .. }
            | Self::QuotaExceeded { .. }
            | Self::Status(_) => None,
        }
    }
}
