// SPDX-License-Identifier: AGPL-3.0-or-later
//! HTTP to the Bakkit server. One place owns timeouts, size limits and the
//! redirect policy, so no caller can loosen them by accident.

use std::fmt;
use std::time::Duration;

use bakkit_protocol::{Capabilities, ErrorBody, SessionToken};
use serde::Serialize;
use serde::de::DeserializeOwned;
use ureq::http::Response;
use ureq::http::header::{AUTHORIZATION, LOCATION};
use ureq::{Agent, Body};

use crate::ServerUrl;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Every JSON answer of the API is small; anything larger is not this API.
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

/// The agent's connection to one server. Every request goes through
/// [`answer`], so none can follow a redirect or read an unbounded body.
pub(crate) struct Transport(Agent);

impl Transport {
    pub(crate) fn new() -> Self {
        Self(agent())
    }

    pub(crate) fn get<T: DeserializeOwned>(
        &self,
        url: &str,
        token: Option<&SessionToken>,
    ) -> Result<T, FetchError> {
        let mut request = self.0.get(url);
        if let Some(token) = token {
            request = request.header(AUTHORIZATION, token.authorization().as_str());
        }
        answer(request.call().map_err(FetchError::Transport)?)
    }

    pub(crate) fn post<T: DeserializeOwned>(
        &self,
        url: &str,
        body: &impl Serialize,
    ) -> Result<T, FetchError> {
        answer(
            self.0
                .post(url)
                .send_json(body)
                .map_err(FetchError::Transport)?,
        )
    }
}

fn answer<T: DeserializeOwned>(mut response: Response<Body>) -> Result<T, FetchError> {
    let status = response.status();
    if status.is_redirection() {
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        return Err(FetchError::Redirected { location });
    }
    let body = response.body_mut().with_config().limit(JSON_BODY_LIMIT);
    if status.is_success() {
        return body.read_json().map_err(FetchError::Malformed);
    }
    Err(match body.read_json::<ErrorBody>() {
        Ok(refusal) => FetchError::Refused {
            status: status.as_u16(),
            code: refusal.error.code,
        },
        Err(_) => FetchError::Status(status.as_u16()),
    })
}

/// Reads what the server offers. Sends no account detail and no secret.
pub fn fetch_capabilities(server: &ServerUrl) -> Result<Capabilities, FetchError> {
    Transport::new().get(&server.endpoint("capabilities"), None)
}

impl FetchError {
    /// Whether the server refused with this API error code.
    pub fn is_refusal(&self, expected: &str) -> bool {
        matches!(self, Self::Refused { code, .. } if code == expected)
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Refused { status, .. } | Self::Status(status) => Some(*status),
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
            | Self::Status(_) => None,
        }
    }
}
