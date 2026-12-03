// SPDX-License-Identifier: AGPL-3.0-or-later
//! A local HTTP server for tests: one request per connection, answered by a
//! closure the test supplies.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use crate::{LoopbackHttp, ServerUrl};

/// What a test answers a request with: status and JSON body.
pub(crate) type Answer = (u16, String);

/// Serves until the test process ends. `answer` gets the request as it was
/// received, head and body.
pub(crate) fn serve(answer: impl Fn(&str) -> Answer + Send + 'static) -> ServerUrl {
    serve_raw(move |request| {
        let (status, body) = answer(request);
        response(status, body.len(), &body)
    })
}

/// The answers that open a read session with any key, for a test whose
/// subject is what happens after. None for every other request.
pub(crate) fn sign_in(request: &str) -> Option<Answer> {
    let line = request.lines().next().unwrap_or_default();
    if line.contains("/challenges ") {
        let body = format!(
            r#"{{"challenge_id":"{}","nonce":"{}","expires_at":4102444800,"repository_id":"{}","epoch":1,"generation":1}}"#,
            "c1".repeat(16),
            "d2".repeat(32),
            "e3".repeat(16),
        );
        Some((200, body))
    } else if line.contains("/sessions ") {
        let body = format!(
            r#"{{"token":"{}","scope":"read","expires_at":4102444800}}"#,
            "5a".repeat(32)
        );
        Some((200, body))
    } else {
        None
    }
}

/// What a request asked for below its account, query included:
/// `leases/<id>/renew`, `events?after=3`.
pub(crate) fn account_route(request: &str) -> String {
    let target = request.split(' ').nth(1).unwrap_or_default();
    let below_accounts = target.split_once("/accounts/").map_or("", |(_, rest)| rest);
    below_accounts
        .split_once('/')
        .map_or("", |(_, route)| route)
        .to_owned()
}

/// A response that announces `announced` bytes of body and sends `body`:
/// with a shorter one the connection ends in the middle of the answer.
pub(crate) fn response(status: u16, announced: usize, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} Scripted\r\nContent-Type: application/json\r\nContent-Length: {announced}\r\nConnection: close\r\n\r\n{body}"
    )
}

/// Like [`serve`], with the bytes of the whole response in the test's hands.
pub(crate) fn serve_raw(answer: impl Fn(&str) -> String + Send + 'static) -> ServerUrl {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let response = answer(&read_request(&mut stream));
            // A client that gave up on the connection is the test's business.
            let _ = stream.write_all(response.as_bytes());
        }
    });
    ServerUrl::parse(&url, LoopbackHttp::Allow).unwrap()
}

/// The head and, when the head announces one, the whole body.
pub(crate) fn read_request(stream: &mut impl Read) -> String {
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&received).to_lowercase();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let announced = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map_or(0, |length| length.trim().parse::<usize>().unwrap());
            if body.len() >= announced {
                break;
            }
        }
        match stream.read(&mut buffer) {
            Ok(count) if count > 0 => received.extend_from_slice(&buffer[..count]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&received).into_owned()
}
