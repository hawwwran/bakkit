// SPDX-License-Identifier: AGPL-3.0-or-later
//! HTTP to the Bakkit server. One place owns timeouts, size limits and the
//! redirect policy, so no caller can loosen them by accident.

use std::fmt;
use std::time::Duration;

use bakkit_protocol::{Capabilities, ErrorBody, ErrorCode, SessionToken};
use serde::Serialize;
use serde::de::DeserializeOwned;
use ureq::http::Response;
use ureq::http::header::{AUTHORIZATION, CONTENT_TYPE, LOCATION};
use ureq::{Agent, Body};

use crate::ServerUrl;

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
        answer(
            request.call().map_err(FetchError::Transport)?,
            JSON_BODY_LIMIT,
        )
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
            JSON_BODY_LIMIT,
        )
    }

    /// A JSON answer that may be larger than the usual limit.
    pub(crate) fn get_up_to<T: DeserializeOwned>(
        &self,
        url: &str,
        token: &SessionToken,
        limit: u64,
    ) -> Result<T, FetchError> {
        let request = self
            .0
            .get(url)
            .header(AUTHORIZATION, token.authorization().as_str());
        answer(request.call().map_err(FetchError::Transport)?, limit)
    }

    pub(crate) fn post_with_session<T: DeserializeOwned>(
        &self,
        url: &str,
        token: &SessionToken,
        body: &impl Serialize,
    ) -> Result<T, FetchError> {
        answer(
            self.0
                .post(url)
                .header(AUTHORIZATION, token.authorization().as_str())
                .send_json(body)
                .map_err(FetchError::Transport)?,
            JSON_BODY_LIMIT,
        )
    }

    /// Sends ciphertext as the body.
    pub(crate) fn post_bytes<T: DeserializeOwned>(
        &self,
        url: &str,
        token: &SessionToken,
        body: &[u8],
    ) -> Result<T, FetchError> {
        answer(
            self.0
                .post(url)
                .config()
                .timeout_global(Some(TRANSFER_TIMEOUT))
                .build()
                .header(AUTHORIZATION, token.authorization().as_str())
                .header(CONTENT_TYPE, "application/octet-stream")
                .send(body)
                .map_err(FetchError::Transport)?,
            JSON_BODY_LIMIT,
        )
    }

    /// Reads a body of at most `limit` bytes; a longer one is an error, not
    /// a truncated answer.
    pub(crate) fn get_bytes(
        &self,
        url: &str,
        token: &SessionToken,
        limit: u64,
    ) -> Result<Vec<u8>, FetchError> {
        let mut response = self
            .0
            .get(url)
            .config()
            .timeout_global(Some(TRANSFER_TIMEOUT))
            .build()
            .header(AUTHORIZATION, token.authorization().as_str())
            .call()
            .map_err(FetchError::Transport)?;
        if response.status().is_success() {
            return response
                .body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .map_err(body_error);
        }
        Err(refusal(response))
    }
}

fn answer<T: DeserializeOwned>(mut response: Response<Body>, limit: u64) -> Result<T, FetchError> {
    if response.status().is_success() {
        return response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_json()
            .map_err(body_error);
    }
    Err(refusal(response))
}

/// A body that stopped arriving is a failure of the connection, and asking
/// again may get all of it. One that arrived and is too long or not the
/// JSON this API defines will be the same next time.
fn body_error(error: ureq::Error) -> FetchError {
    let interrupted = match &error {
        ureq::Error::Io(_) | ureq::Error::Timeout(_) => true,
        // `Other` is how the library passes its own errors, the size limit
        // among them, through a reader.
        ureq::Error::Json(json) => {
            json.is_io() && json.io_error_kind() != Some(std::io::ErrorKind::Other)
        }
        _ => false,
    };
    if interrupted {
        FetchError::Transport(error)
    } else {
        FetchError::Malformed(error)
    }
}

/// What an answer that is not a success means.
fn refusal(mut response: Response<Body>) -> FetchError {
    let status = response.status();
    if status.is_redirection() {
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        return FetchError::Redirected { location };
    }
    let body = response.body_mut().with_config().limit(JSON_BODY_LIMIT);
    match body.read_json::<ErrorBody>().map(|body| body.error) {
        Ok(ErrorCode {
            required_bytes: Some(required_bytes),
            available_bytes: Some(available_bytes),
            ..
        }) => FetchError::QuotaExceeded {
            required_bytes,
            available_bytes,
        },
        Ok(error) => FetchError::Refused {
            status: status.as_u16(),
            code: error.code,
        },
        Err(_) => FetchError::Status(status.as_u16()),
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
