// SPDX-License-Identifier: AGPL-3.0-or-later
//! Talking to the running agent (ADR 0011, section 2): one request per
//! connection to its socket, one line of JSON each way. No secret and no
//! file content crosses it.
//!
//! What does not need a running agent (selecting folders, pausing) is done
//! directly on the state when none runs, under the same lock an agent
//! would hold.

use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::host::{self, HostError};
use super::keys::StateDir;
use super::{Agent, Status};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "kebab-case")]
pub enum Request {
    Status,
    Quit,
    Pause,
    Resume,
    Rescan,
    /// Ask the server now what it has to say about the account: what
    /// waits to be removed, whether it is closing. No folder is looked at.
    CheckAccount,
    /// A second start of the application: the running one shows itself.
    Activate,
    AddRoot {
        path: PathBuf,
    },
    RemoveRoot {
        path: PathBuf,
    },
    ConfirmEmptyRoot {
        path: PathBuf,
    },
    Dismiss {
        kind: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    /// Whether an agent process answered, as opposed to the state on disk.
    pub running: bool,
    pub message: Option<String>,
    pub status: Option<Status>,
}

#[derive(Debug)]
pub enum ControlError {
    Io(io::Error),
    /// The answer was not a line of the JSON this version defines.
    Malformed,
    Host(HostError),
}

/// What the host does after answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Then {
    GoOn,
    Quit,
    Activate,
}

/// Sends a request to the running agent, or carries it out on the state
/// directory when no agent runs.
pub fn request(directory: &StateDir, request: &Request) -> Result<Response, ControlError> {
    // An agent that holds the lock and has not bound its socket yet is
    // about to: ask again. One that is ending drops the clients it did
    // not get to, which a client sees as a reset or a closed pipe.
    for _ in 0..20 {
        match ask(directory, request) {
            Err(ControlError::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::BrokenPipe
                ) => {}
            answer => return answer,
        }
        match host::apply_stopped(directory, request) {
            Err(HostError::AlreadyRunning) => std::thread::sleep(Duration::from_millis(100)),
            Err(error) => return Err(ControlError::Host(error)),
            Ok(response) => return Ok(response),
        }
    }
    Err(ControlError::Host(HostError::AlreadyRunning))
}

fn ask(directory: &StateDir, request: &Request) -> Result<Response, ControlError> {
    let mut stream = UnixStream::connect(directory.socket()).map_err(ControlError::Io)?;
    // Longer than the service itself waits for the agent's thread
    // (`host::REQUEST_PATIENCE`), so that its answer is what arrives.
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .map_err(ControlError::Io)?;
    let mut line = serde_json::to_string(request).expect("a request has no map keys that can fail");
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(ControlError::Io)?;
    let mut answer = String::new();
    BufReader::new(stream)
        .read_line(&mut answer)
        .map_err(ControlError::Io)?;
    // Accepted by the kernel for an agent that was ending and never read
    // it: nobody is behind the socket, as if it had refused.
    if answer.is_empty() {
        return Err(ControlError::Io(io::ErrorKind::ConnectionRefused.into()));
    }
    serde_json::from_str(&answer).map_err(|_| ControlError::Malformed)
}

/// Carries a request out on an agent, running or not.
pub(crate) fn apply(
    agent: &mut Agent,
    request: &Request,
    running: bool,
    now: i64,
) -> (Response, Then) {
    let done = |message: Option<String>| Response {
        ok: true,
        running,
        message,
        status: None,
    };
    let refused = |message: String| Response {
        ok: false,
        running,
        message: Some(message),
        status: None,
    };
    let outcome = match request {
        Request::Status => agent.status().map(|status| Response {
            status: Some(status),
            ..done(None)
        }),
        Request::Quit if running => return (done(None), Then::Quit),
        Request::Activate if running => return (done(None), Then::Activate),
        Request::Quit | Request::Activate => {
            return (refused("no agent is running".into()), Then::GoOn);
        }
        Request::Pause => agent.set_paused(true).map(|()| done(None)),
        Request::Resume => agent.set_paused(false).map(|()| done(None)),
        Request::Rescan => agent.request_rescan().map(|()| done(None)),
        Request::CheckAccount => {
            agent.check_account_now();
            Ok(done(None))
        }
        Request::Dismiss { kind } => agent.dismiss(kind).map(|()| done(None)),
        Request::AddRoot { path } => Ok(match agent.add_root(path, now) {
            Ok(path) => done(Some(path)),
            Err(error) => refused(error.to_string()),
        }),
        Request::RemoveRoot { path } => Ok(match agent.remove_root(path) {
            Ok(path) => done(Some(path)),
            Err(error) => refused(error.to_string()),
        }),
        Request::ConfirmEmptyRoot { path } => Ok(match agent.confirm_empty_root(path, now) {
            Ok(path) => done(Some(path)),
            Err(error) => refused(error.to_string()),
        }),
    };
    match outcome {
        Ok(response) => (response, Then::GoOn),
        Err(error) => (refused(error.to_string()), Then::GoOn),
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "the agent's socket: {error}"),
            Self::Malformed => {
                f.write_str("the agent's answer is not one this version understands")
            }
            Self::Host(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ControlError {}
