// SPDX-License-Identifier: AGPL-3.0-or-later
//! The transport of the desktop: `ureq`, with redirects never followed.

use std::time::{Duration, Instant};

use bakkit_protocol::{ErrorBody, SessionToken};
use serde::Serialize;
use serde::de::DeserializeOwned;
use ureq::http::Response;
use ureq::http::header::{AUTHORIZATION, CONTENT_TYPE, LOCATION};
use ureq::{Agent, Body};

use super::{FetchError, JSON_BODY_LIMIT, REQUEST_TIMEOUT, TRANSFER_TIMEOUT, refusal_of};

pub(crate) type TransportError = ureq::Error;

/// A clock that only goes forward, for what is measured from an answer of
/// the server's and not from the time of day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Monotonic(Instant);

impl Monotonic {
    pub(crate) fn now() -> Self {
        Self(Instant::now())
    }

    pub(crate) fn after(self, duration: Duration) -> Self {
        Self(self.0 + duration)
    }
}

/// Waits before a request is sent again.
pub(crate) fn pause(duration: Duration) {
    std::thread::sleep(duration);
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
    refusal_of(
        status.as_u16(),
        body.read_json::<ErrorBody>().map(|body| body.error).ok(),
    )
}
