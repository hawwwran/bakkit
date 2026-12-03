// SPDX-License-Identifier: AGPL-3.0-or-later
//! The process around the agent (ADR 0011, section 2): one agent per state
//! directory, held by a lock the kernel releases when the process ends
//! however it ends, and a socket for the user's other processes.

use std::fmt;
use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::control::{self, Request, Response, Then};
use super::engine::Timing;
use super::keys::{NoSecret, SecretSource, StateDir};
use super::{Agent, AgentError};

/// The longest a request line may be; a path is at most 4096 bytes.
const REQUEST_LIMIT: u64 = 16 * 1024;

#[derive(Debug)]
pub enum HostError {
    /// Another agent holds the state directory.
    AlreadyRunning,
    Io(io::Error),
    Agent(AgentError),
}

/// Held for as long as this process is the agent of the state directory.
pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    pub fn take(directory: &StateDir) -> Result<Self, HostError> {
        directory.create().map_err(HostError::Io)?;
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(directory.lock())
            .map_err(HostError::Io)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(HostError::AlreadyRunning),
            Err(TryLockError::Error(error)) => Err(HostError::Io(error)),
        }
    }

    /// Like [`Self::take`], for a process that is to become the agent: a
    /// command that looks at the state of a stopped agent holds the lock
    /// for a moment, and that is not an agent running.
    fn take_as_agent(directory: &StateDir) -> Result<Self, HostError> {
        let mut tries = 0;
        loop {
            match Self::take(directory) {
                Err(HostError::AlreadyRunning) if tries < 20 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(50));
                }
                outcome => return outcome,
            }
        }
    }
}

/// Runs the agent until it is told to quit. `on_activate` is called when a
/// second start of the application asks this one to show itself.
///
/// Returns [`HostError::AlreadyRunning`] without touching anything when
/// another agent has the state directory.
pub fn run(
    directory: StateDir,
    secrets: Box<dyn SecretSource>,
    timing: Timing,
    mut on_activate: impl FnMut(),
) -> Result<(), HostError> {
    let _lock = InstanceLock::take_as_agent(&directory)?;
    let socket = directory.socket();
    // Left by an agent that did not get to remove it. Nobody listens on
    // it: the lock says so.
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).map_err(HostError::Io)?;
    fs::set_permissions(&socket, Permissions::from_mode(0o600)).map_err(HostError::Io)?;
    listener.set_nonblocking(true).map_err(HostError::Io)?;

    let mut agent = Agent::open(directory, secrets, timing).map_err(HostError::Agent)?;
    let outcome = serve(&mut agent, &listener, &mut on_activate);
    let _ = fs::remove_file(&socket);
    outcome
}

fn serve(
    agent: &mut Agent,
    listener: &UnixListener,
    on_activate: &mut dyn FnMut(),
) -> Result<(), HostError> {
    loop {
        let wake = agent.run_once(now()).map_err(HostError::Agent)?;
        wait(agent, listener, wake - now()).map_err(HostError::Io)?;
        loop {
            let stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(HostError::Io(error)),
            };
            // A client that hangs up or cannot be answered does not stop
            // the agent.
            match answer(agent, stream) {
                Ok(Then::Quit) => return Ok(()),
                Ok(Then::Activate) => on_activate(),
                Ok(Then::GoOn) | Err(_) => {}
            }
        }
    }
}

/// Sleeps until a watched folder changes, a client connects or `seconds`
/// have passed.
fn wait(agent: &Agent, listener: &UnixListener, seconds: i64) -> io::Result<()> {
    // Never zero: a round that asks for the next one at once still lets a
    // client in between.
    let timeout = Timespec {
        tv_sec: seconds.clamp(0, 3600),
        tv_nsec: if seconds <= 0 { 10_000_000 } else { 0 },
    };
    let changes = agent.changes_fd();
    let mut descriptors = vec![PollFd::new(listener, PollFlags::IN)];
    if let Some(changes) = &changes {
        descriptors.push(PollFd::new(changes, PollFlags::IN));
    }
    match poll(&mut descriptors, Some(&timeout)) {
        Ok(_) => Ok(()),
        Err(rustix::io::Errno::INTR) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn answer(agent: &mut Agent, stream: UnixStream) -> io::Result<Then> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(io::Read::take(&stream, REQUEST_LIMIT)).read_line(&mut line)?;
    let request: Request = match serde_json::from_str(&line) {
        Ok(request) => request,
        // Another version's request, or no request at all: said, not done.
        Err(_) => {
            let refusal = Response {
                ok: false,
                running: true,
                message: Some("this agent does not know that request".to_owned()),
                status: None,
            };
            send(&stream, &refusal)?;
            return Ok(Then::GoOn);
        }
    };
    let (response, then) = control::apply(agent, &request, true, now());
    send(&stream, &response)?;
    Ok(then)
}

fn send(mut stream: &UnixStream, response: &Response) -> io::Result<()> {
    let mut line =
        serde_json::to_string(response).expect("a response has no map keys that can fail");
    line.push('\n');
    stream.write_all(line.as_bytes())
}

/// Carries a request out on the state directory while no agent runs.
pub(crate) fn apply_stopped(
    directory: &StateDir,
    request: &Request,
) -> Result<Response, HostError> {
    struct NotAsked;
    impl SecretSource for NotAsked {
        fn secret(&self) -> Result<zeroize::Zeroizing<Vec<u8>>, NoSecret> {
            Err(NoSecret::Unavailable("no agent is running".to_owned()))
        }
    }
    let _lock = InstanceLock::take(directory)?;
    let mut agent = Agent::open(directory.clone(), Box::new(NotAsked), Timing::default())
        .map_err(HostError::Agent)?;
    Ok(control::apply(&mut agent, request, false, now()).0)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => f.write_str("Bakkit is running already"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Agent(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for HostError {}
