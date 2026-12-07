// SPDX-License-Identifier: AGPL-3.0-or-later
//! The process around the agent (ADR 0011, section 2): one agent per state
//! directory, held by a lock the kernel releases when the process ends
//! however it ends, and a socket for the user's other processes.

use std::fmt;
use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::pipe::{PipeFlags, pipe_with};

use super::control::{self, Request, Response, Then};
use super::engine::Timing;
use super::keys::{AccountRecord, NoSecret, SecretSource, StateDir};
use super::{Activity, Agent, AgentError, Status};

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

/// The agent on a thread of its own, and the way for the rest of the
/// process to see it and to tell it things.
///
/// The thread works in rounds that can be long. [`Self::status`] does not
/// wait for one to end, and a request interrupts the round it arrives in.
pub struct Service {
    board: Arc<Board>,
    thread: Mutex<Option<JoinHandle<Result<(), HostError>>>>,
    /// Releases the state directory when the service is dropped.
    _lock: InstanceLock,
}

/// What the agent's thread shares with the others.
struct Board {
    /// Set when the service starts: setting a device up happens while
    /// no service runs.
    account: Option<AccountRecord>,
    status: Mutex<Status>,
    activity: Activity,
    requests: Mutex<mpsc::Sender<Asked>>,
    /// Written to when a request is waiting: ends the thread's sleep.
    wake: OwnedFd,
    woken: OwnedFd,
    /// Its other end is the thread's, closed when the thread ends: what
    /// the socket's loop sleeps on besides its clients.
    ended: OwnedFd,
}

struct Asked {
    request: Request,
    answer: mpsc::Sender<Response>,
    /// Whether the agent took the request up or its sender gave up
    /// waiting, whichever came first.
    fate: Arc<AtomicU8>,
}

const WAITING: u8 = 0;
const TAKEN: u8 = 1;
const GIVEN_UP: u8 = 2;

/// How long a request waits for the agent's thread: behind the listing of
/// a folder or a request to the server, which nothing interrupts. Shorter
/// than a client of the socket waits for its answer.
const REQUEST_PATIENCE: Duration = Duration::from_secs(100);

impl Service {
    /// Makes this process the agent of the state directory and starts it.
    ///
    /// Returns [`HostError::AlreadyRunning`] without touching anything
    /// when another agent has the state directory.
    pub fn start(
        directory: StateDir,
        secrets: Box<dyn SecretSource>,
        timing: Timing,
    ) -> Result<Self, HostError> {
        let lock = InstanceLock::take_as_agent(&directory)?;
        let mut agent = Agent::open(directory, secrets, timing).map_err(HostError::Agent)?;
        let flags = PipeFlags::CLOEXEC | PipeFlags::NONBLOCK;
        let (woken, wake) = pipe_with(flags).map_err(|error| HostError::Io(error.into()))?;
        let (ended, ends) = pipe_with(flags).map_err(|error| HostError::Io(error.into()))?;
        let (requests, asked) = mpsc::channel();
        let board = Arc::new(Board {
            account: agent.account().map_err(HostError::Agent)?,
            status: Mutex::new(agent.status().map_err(HostError::Agent)?),
            activity: agent.activity(),
            requests: Mutex::new(requests),
            wake,
            woken,
            ended,
        });
        let shared = Arc::clone(&board);
        let thread = std::thread::Builder::new()
            .name("bakkit-agent".to_owned())
            .spawn(move || {
                let outcome = work(&mut agent, &shared, &asked);
                // After the agent, so that whoever this wakes finds the
                // database closed.
                drop(agent);
                drop(ends);
                outcome
            })
            .map_err(HostError::Io)?;
        Ok(Self {
            board,
            thread: Mutex::new(Some(thread)),
            _lock: lock,
        })
    }

    /// The account this device backs up to; `None` before it is set up.
    pub fn account(&self) -> Option<&AccountRecord> {
        self.board.account.as_ref()
    }

    /// The agent's state as of its last round, with what it is reading at
    /// this moment. Never waits for the agent.
    pub fn status(&self) -> Status {
        let mut status = lock(&self.board.status).clone();
        status.working_on = self.board.activity.working_on();
        status
    }

    /// Carries a request out. The round the agent is in ends early for it.
    /// `quit` is answered when the agent's thread is about to end;
    /// `activate` is the caller's own business and is refused here.
    ///
    /// A request the agent did not get to in time is refused and not
    /// carried out later.
    pub fn request(&self, request: Request) -> Response {
        self.ask(request)
            .unwrap_or_else(|| refusal("the agent has ended"))
    }

    /// [`Self::request`], with `None` when there is no agent to ask any
    /// more.
    fn ask(&self, request: Request) -> Option<Response> {
        let refused = |message: &str| Some(refusal(message));
        match request {
            Request::Status => return Some(done(Some(self.status()))),
            Request::Activate => return refused("only a window can be shown"),
            _ => {}
        }
        let (answer, answered) = mpsc::channel();
        let fate = Arc::new(AtomicU8::new(WAITING));
        // Counted before the request can be seen: the agent's thread
        // takes the count back for every request it receives.
        self.board.activity.interrupt();
        let asked = Asked {
            request,
            answer,
            fate: Arc::clone(&fate),
        };
        if lock(&self.board.requests).send(asked).is_err() {
            self.board.activity.served();
            return None;
        }
        // A full pipe means the thread has been told already.
        let _ = rustix::io::write(&self.board.wake, &[1]);
        match answered.recv_timeout(REQUEST_PATIENCE) {
            Ok(response) => Some(response),
            // Dropped unanswered with the thread's end of the channel.
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let given_up =
                    fate.compare_exchange(WAITING, GIVEN_UP, Ordering::SeqCst, Ordering::SeqCst);
                match given_up {
                    Ok(_) => refused("the agent is busy and did not get to the request"),
                    // Taken up this very moment: its answer is on the way.
                    Err(_) => answered.recv().ok(),
                }
            }
        }
    }

    /// Whether the agent's thread has ended, by a request to quit or by an
    /// error that [`Self::stop`] returns.
    pub fn is_finished(&self) -> bool {
        lock(&self.thread)
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
    }

    /// Ends the agent after what it is doing right now, and waits for it.
    pub fn stop(&self) -> Result<(), HostError> {
        // Asked until it is taken up: a quit that gave up waiting would
        // leave the join below waiting for an agent nobody told.
        while !self.is_finished() && !self.request(Request::Quit).ok {}
        // Taken out in a statement of its own: the lock is not held while
        // the thread is waited for, so `is_finished` never waits with it.
        let thread = lock(&self.thread).take();
        match thread {
            Some(thread) => thread
                .join()
                .unwrap_or_else(|_| Err(HostError::Io(io::Error::other("the agent panicked")))),
            None => Ok(()),
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        // The thread owns the agent and would go on working on a state
        // directory whose lock this drop releases.
        let _ = self.stop();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // What these guard is replaced as a whole, never half-written.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The agent's thread: requests first, then a round of work, then sleep
/// until a folder changes, a request arrives or a pause ends.
fn work(agent: &mut Agent, board: &Board, asked: &mpsc::Receiver<Asked>) -> Result<(), HostError> {
    loop {
        let mut drained = [0u8; 64];
        while rustix::io::read(&board.woken, &mut drained).is_ok_and(|count| count > 0) {}
        while let Ok(asked) = asked.try_recv() {
            board.activity.served();
            let taken =
                asked
                    .fate
                    .compare_exchange(WAITING, TAKEN, Ordering::SeqCst, Ordering::SeqCst);
            if taken.is_err() {
                continue;
            }
            let (response, then) = control::apply(agent, &asked.request, true, now());
            // The state first, so that whoever gets the answer sees what
            // the request did. The answer goes out even when the state
            // cannot be read: the request was carried out. Nobody waiting
            // for the answer is no reason to stop.
            let refreshed = agent.status();
            if let Ok(status) = &refreshed {
                *lock(&board.status) = status.clone();
            }
            let _ = asked.answer.send(response);
            if then == Then::Quit {
                return Ok(());
            }
            refreshed.map_err(HostError::Agent)?;
        }
        let wake = agent.run_once(now()).map_err(HostError::Agent)?;
        *lock(&board.status) = agent.status().map_err(HostError::Agent)?;
        // A request ended the round: back to the top for it.
        if board.activity.interrupted() {
            continue;
        }
        wait(agent, &board.woken, wake - now()).map_err(HostError::Io)?;
    }
}

/// Sleeps until a watched folder changes, a request arrives or `seconds`
/// have passed.
fn wait(agent: &Agent, woken: &OwnedFd, seconds: i64) -> io::Result<()> {
    // Never zero: a round that asks for the next one at once still lets
    // the rest of the machine in between.
    let timeout = Timespec {
        tv_sec: seconds.clamp(0, 3600),
        tv_nsec: if seconds <= 0 { 10_000_000 } else { 0 },
    };
    let changes = agent.changes_fd();
    let mut descriptors = vec![PollFd::new(woken, PollFlags::IN)];
    if let Some(changes) = &changes {
        descriptors.push(PollFd::new(changes, PollFlags::IN));
    }
    match poll(&mut descriptors, Some(&timeout)) {
        Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Answers the control socket for a running service until the agent
/// ends, by a request to quit or by itself. `on_activate` is called when
/// a second start of the application asks this one to show itself.
pub fn serve(
    service: &Service,
    directory: &StateDir,
    mut on_activate: impl FnMut(),
) -> io::Result<()> {
    let socket = directory.socket();
    // Left by an agent that did not get to remove it. Nobody listens on
    // it: the service holds the lock.
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let outcome = accept(service, &listener, &mut on_activate);
    let _ = fs::remove_file(&socket);
    outcome
}

fn accept(
    service: &Service,
    listener: &UnixListener,
    on_activate: &mut dyn FnMut(),
) -> io::Result<()> {
    std::thread::scope(|clients| {
        loop {
            let mut waiting = [
                PollFd::new(listener, PollFlags::IN),
                PollFd::new(&service.board.ended, PollFlags::IN),
            ];
            match poll(&mut waiting, None) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            }
            // The thread closed its end: there is no agent to ask.
            if !waiting[1].revents().is_empty() {
                return Ok(());
            }
            loop {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(error),
                };
                // A client that hangs up or cannot be read does not stop
                // the agent.
                let Ok(request) = read_request(&stream) else {
                    continue;
                };
                match request {
                    None => {
                        let _ = send(&stream, &refusal("this agent does not know that request"));
                    }
                    // Asked for before the answer: the second start that is
                    // told "done" exits, and the request must be recorded
                    // by then.
                    Some(Request::Activate) => {
                        on_activate();
                        let _ = send(&stream, &done(None));
                    }
                    Some(Request::Status) => {
                        let _ = send(&stream, &done(Some(service.status())));
                    }
                    // Anything else can wait for the agent's thread, and
                    // the clients behind it are not made to wait with it.
                    Some(request) => {
                        clients.spawn(move || {
                            // No answer from an agent that is ending: the
                            // client then does what it does when none
                            // runs, instead of being told "no".
                            if let Some(response) = service.ask(request) {
                                let _ = send(&stream, &response);
                            }
                        });
                    }
                }
            }
        }
    })
}

fn done(status: Option<Status>) -> Response {
    Response {
        ok: true,
        running: true,
        message: None,
        status,
    }
}

fn refusal(message: &str) -> Response {
    Response {
        ok: false,
        running: true,
        message: Some(message.to_owned()),
        status: None,
    }
}

/// Runs the agent and its socket until it is told to quit: the whole of a
/// process that is nothing but the agent.
///
/// Returns [`HostError::AlreadyRunning`] without touching anything when
/// another agent has the state directory.
pub fn run(
    directory: StateDir,
    secrets: Box<dyn SecretSource>,
    timing: Timing,
    on_activate: impl FnMut(),
) -> Result<(), HostError> {
    let service = Service::start(directory.clone(), secrets, timing)?;
    let served = serve(&service, &directory, on_activate);
    let stopped = service.stop();
    served.map_err(HostError::Io)?;
    stopped
}

/// The request of one client; `None` for a line that is none: another
/// version's request, or no request at all.
fn read_request(stream: &UnixStream) -> io::Result<Option<Request>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(io::Read::take(stream, REQUEST_LIMIT)).read_line(&mut line)?;
    Ok(serde_json::from_str(&line).ok())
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
