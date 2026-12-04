// SPDX-License-Identifier: AGPL-3.0-or-later
//! The transport inside a worker of the recovery page: the browser's own
//! HTTP, asked synchronously (ADR 0013, section 2).
//!
//! A worker may wait for an answer; a page may not. That is what lets the
//! client's code be the same blocking code here and on the desktop.
//!
//! The browser follows redirects by itself and cannot be told not to. An
//! answer that came from another address than the one asked is refused
//! here, after the fact; that the request could not have left the page's
//! origin is the page's Content-Security-Policy (`connect-src 'self'`).
//!
//! An answer's length is checked against the request's limit only once it
//! is read whole: a synchronous request cannot be stopped part way. A
//! server that sends too much costs the worker memory; it serves the page
//! itself, so it could do that and worse with the page's own code.

use std::fmt;
use std::time::Duration;

use bakkit_protocol::{ErrorBody, SessionToken};
use js_sys::{Reflect, Uint8Array};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{XmlHttpRequest, XmlHttpRequestResponseType};

use super::{FetchError, JSON_BODY_LIMIT, REQUEST_TIMEOUT, TRANSFER_TIMEOUT, refusal_of};

/// Why the browser gave no answer, or why the answer was not the API's.
#[derive(Debug)]
pub struct TransportError(String);

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TransportError {}

fn thrown(value: &JsValue) -> TransportError {
    let message = Reflect::get(value, &JsValue::from_str("message"))
        .ok()
        .and_then(|message| message.as_string())
        .or_else(|| value.as_string())
        .unwrap_or_else(|| "the browser gave no reason".to_owned());
    TransportError(message)
}

/// Milliseconds of `performance.now()`: a clock that only goes forward.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub(crate) struct Monotonic(f64);

impl Monotonic {
    pub(crate) fn now() -> Self {
        let performance = Reflect::get(&js_sys::global(), &JsValue::from_str("performance"));
        let now = performance
            .and_then(|performance| {
                let now = Reflect::get(&performance, &JsValue::from_str("now"))?;
                now.unchecked_into::<js_sys::Function>().call0(&performance)
            })
            .ok()
            .and_then(|now| now.as_f64());
        // Without the clock a lease is renewed at every step, which costs
        // requests and loses nothing.
        Self(now.unwrap_or(f64::MAX))
    }

    pub(crate) fn after(self, duration: Duration) -> Self {
        Self(self.0 + duration.as_secs_f64() * 1000.0)
    }
}

/// A worker cannot sleep without holding its thread in a loop. A request
/// that failed is sent again at once; the person in front of the page is
/// the one who waits and tries again.
pub(crate) fn pause(_: Duration) {}

enum Sent<'a> {
    Nothing,
    Json(String),
    Bytes(&'a [u8]),
}

pub(crate) struct Transport;

impl Transport {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn get<T: DeserializeOwned>(
        &self,
        url: &str,
        token: Option<&SessionToken>,
    ) -> Result<T, FetchError> {
        json(exchange(
            "GET",
            url,
            token,
            Sent::Nothing,
            REQUEST_TIMEOUT,
            JSON_BODY_LIMIT,
        )?)
    }

    pub(crate) fn post<T: DeserializeOwned>(
        &self,
        url: &str,
        body: &impl Serialize,
    ) -> Result<T, FetchError> {
        json(exchange(
            "POST",
            url,
            None,
            sent(body)?,
            REQUEST_TIMEOUT,
            JSON_BODY_LIMIT,
        )?)
    }

    pub(crate) fn get_up_to<T: DeserializeOwned>(
        &self,
        url: &str,
        token: &SessionToken,
        limit: u64,
    ) -> Result<T, FetchError> {
        json(exchange(
            "GET",
            url,
            Some(token),
            Sent::Nothing,
            REQUEST_TIMEOUT,
            limit,
        )?)
    }

    pub(crate) fn post_with_session<T: DeserializeOwned>(
        &self,
        url: &str,
        token: &SessionToken,
        body: &impl Serialize,
    ) -> Result<T, FetchError> {
        json(exchange(
            "POST",
            url,
            Some(token),
            sent(body)?,
            REQUEST_TIMEOUT,
            JSON_BODY_LIMIT,
        )?)
    }

    pub(crate) fn post_bytes<T: DeserializeOwned>(
        &self,
        url: &str,
        token: &SessionToken,
        body: &[u8],
    ) -> Result<T, FetchError> {
        json(exchange(
            "POST",
            url,
            Some(token),
            Sent::Bytes(body),
            TRANSFER_TIMEOUT,
            JSON_BODY_LIMIT,
        )?)
    }

    pub(crate) fn get_bytes(
        &self,
        url: &str,
        token: &SessionToken,
        limit: u64,
    ) -> Result<Vec<u8>, FetchError> {
        exchange(
            "GET",
            url,
            Some(token),
            Sent::Nothing,
            TRANSFER_TIMEOUT,
            limit,
        )
    }
}

fn sent(body: &impl Serialize) -> Result<Sent<'static>, FetchError> {
    serde_json::to_string(body)
        .map(Sent::Json)
        .map_err(|error| FetchError::Malformed(TransportError(error.to_string())))
}

fn json<T: DeserializeOwned>(body: Vec<u8>) -> Result<T, FetchError> {
    serde_json::from_slice(&body)
        .map_err(|error| FetchError::Malformed(TransportError(error.to_string())))
}

/// One request and its whole answer. A success gives the body; everything
/// else is the error it means.
fn exchange(
    method: &str,
    url: &str,
    token: Option<&SessionToken>,
    body: Sent<'_>,
    timeout: Duration,
    limit: u64,
) -> Result<Vec<u8>, FetchError> {
    let failed = |error: JsValue| FetchError::Transport(thrown(&error));
    let request = XmlHttpRequest::new().map_err(failed)?;
    request
        .open_with_async(method, url, false)
        .map_err(failed)?;
    request.set_response_type(XmlHttpRequestResponseType::Arraybuffer);
    request.set_timeout(u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX));
    if let Some(token) = token {
        request
            .set_request_header("Authorization", token.authorization().as_str())
            .map_err(failed)?;
    }
    match body {
        Sent::Nothing => request.send(),
        Sent::Json(text) => request
            .set_request_header("Content-Type", "application/json")
            .and_then(|()| request.send_with_opt_str(Some(&text))),
        Sent::Bytes(bytes) => request
            .set_request_header("Content-Type", "application/octet-stream")
            .and_then(|()| request.send_with_opt_u8_array(Some(bytes))),
    }
    .map_err(failed)?;

    let status = request.status().map_err(failed)?;
    // Status 0 is the browser's word for "no answer": refused by the
    // page's policy, no connection, or the time ran out.
    if status == 0 {
        return Err(FetchError::Transport(TransportError(
            "no answer from the server".to_owned(),
        )));
    }
    let answered_by = request.response_url();
    if without_fragment(&answered_by) != without_fragment(url) {
        return Err(FetchError::Redirected {
            location: Some(answered_by),
        });
    }
    let bytes = request
        .response()
        .ok()
        .filter(|response| !response.is_null() && !response.is_undefined())
        .map(|response| Uint8Array::new(&response));
    if (200..300).contains(&status) {
        let Some(bytes) = bytes else {
            return Err(FetchError::Malformed(TransportError(
                "the answer has no body".to_owned(),
            )));
        };
        if u64::from(bytes.length()) > limit {
            return Err(FetchError::Malformed(TransportError(format!(
                "the answer is longer than the {limit} bytes this request allows"
            ))));
        }
        return Ok(bytes.to_vec());
    }
    let error = bytes
        .filter(|bytes| u64::from(bytes.length()) <= JSON_BODY_LIMIT)
        .and_then(|bytes| serde_json::from_slice::<ErrorBody>(&bytes.to_vec()).ok())
        .map(|body| body.error);
    Err(refusal_of(status, error))
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}
