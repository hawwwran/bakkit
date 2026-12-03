// SPDX-License-Identifier: AGPL-3.0-or-later
//! HTTP to the Bakkit server. One place owns timeouts, size limits and the
//! redirect policy, so no caller can loosen them by accident.

use std::fmt;
use std::time::Duration;

use bakkit_protocol::Capabilities;
use ureq::Agent;
use ureq::http::header::LOCATION;

use crate::ServerUrl;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Capabilities are a few hundred bytes; anything larger is not this API.
const CAPABILITIES_BODY_LIMIT: u64 = 64 * 1024;

#[derive(Debug)]
pub enum FetchError {
    /// The server answered with a redirect. Redirects are never followed:
    /// sessions and secrets must not reach an origin the user did not choose,
    /// so the user reconnects to the new address explicitly.
    Redirected {
        location: Option<String>,
    },
    Status(u16),
    Transport(ureq::Error),
    /// The body was not the JSON this API version defines.
    Malformed(ureq::Error),
}

fn agent() -> Agent {
    Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into()
}

/// Reads what the server offers. Sends no account detail and no secret.
pub fn fetch_capabilities(server: &ServerUrl) -> Result<Capabilities, FetchError> {
    let mut response = agent()
        .get(server.endpoint("capabilities"))
        .call()
        .map_err(FetchError::Transport)?;
    let status = response.status();
    if status.is_redirection() {
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        return Err(FetchError::Redirected { location });
    }
    if !status.is_success() {
        return Err(FetchError::Status(status.as_u16()));
    }
    response
        .body_mut()
        .with_config()
        .limit(CAPABILITIES_BODY_LIMIT)
        .read_json()
        .map_err(FetchError::Malformed)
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
            Self::Redirected { .. } | Self::Status(_) => None,
        }
    }
}
