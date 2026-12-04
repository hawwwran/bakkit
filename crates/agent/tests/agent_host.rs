// SPDX-License-Identifier: AGPL-3.0-or-later
//! The agent as the one background process of a session (acceptance F07):
//! a second start does not become a second agent, quitting is clean, and
//! what was set while it ran is there when it runs again. No server is
//! needed: an agent that is not set up yet runs and answers like any other.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bakkit_agent::agent::{
    AgentState, HostError, NoSecret, Request, Response, SecretSource, StateDir, Timing, request,
    run,
};
use bakkit_core::{OsRandom, RandomSource};
use zeroize::Zeroizing;

struct NoKeyring;

impl SecretSource for NoKeyring {
    fn secret(&self) -> Result<Zeroizing<Vec<u8>>, NoSecret> {
        Err(NoSecret::Unavailable("a test".to_owned()))
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let mut suffix = [0u8; 8];
        OsRandom.fill(&mut suffix);
        let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = std::env::temp_dir().join(format!("bakkit-host-{suffix}"));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Starts an agent as its process would and waits until it answers.
fn start(directory: &StateDir, shown: &Arc<AtomicUsize>) -> JoinHandle<Result<(), HostError>> {
    let (directory, shown) = (directory.clone(), Arc::clone(shown));
    let socket = directory.path().parent().unwrap().join("run/agent.sock");
    let host = thread::spawn(move || {
        run(
            directory,
            Box::new(NoKeyring),
            Timing::default(),
            move || {
                shown.fetch_add(1, Ordering::SeqCst);
            },
        )
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !socket.exists() {
        assert!(Instant::now() < deadline, "the agent did not start");
        assert!(!host.is_finished(), "the agent ended at once");
        thread::sleep(Duration::from_millis(10));
    }
    host
}

fn ask(directory: &StateDir, command: Request) -> Response {
    request(directory, &command).unwrap()
}

#[test]
fn a_second_start_shows_the_first_and_quit_ends_it_cleanly() {
    let scratch = Scratch::new();
    let directory = StateDir::at(scratch.0.join("state"), scratch.0.join("run"));
    let folder = scratch.0.join("documents");
    fs::create_dir(&folder).unwrap();
    let shown = Arc::new(AtomicUsize::new(0));

    let host = start(&directory, &shown);
    let status = ask(&directory, Request::Status);
    assert!(status.ok && status.running);
    assert_eq!(status.status.unwrap().state, AgentState::InitialSetup);

    // Starting the application again: no second agent, and the running
    // one is asked to show itself.
    let second = run(
        directory.clone(),
        Box::new(NoKeyring),
        Timing::default(),
        || {},
    );
    assert!(matches!(second, Err(HostError::AlreadyRunning)));
    assert!(ask(&directory, Request::Activate).ok);
    assert_eq!(shown.load(Ordering::SeqCst), 1);
    assert!(!host.is_finished(), "closing a window is not quitting");

    let added = ask(
        &directory,
        Request::AddRoot {
            path: folder.clone(),
        },
    );
    assert_eq!(added.message.as_deref(), folder.to_str());
    let again = ask(
        &directory,
        Request::AddRoot {
            path: folder.clone(),
        },
    );
    assert!(!again.ok);
    assert!(again.message.unwrap().contains("selected already"));
    assert!(ask(&directory, Request::CheckAccount).ok);
    assert!(ask(&directory, Request::Pause).ok);

    // A client that sends rubbish is told so and does not take the agent
    // down.
    {
        use std::io::{BufRead, BufReader, Write};
        let mut stream =
            std::os::unix::net::UnixStream::connect(scratch.0.join("run/agent.sock")).unwrap();
        stream
            .write_all(b"{\"command\":\"format-disk\"}\n")
            .unwrap();
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).unwrap();
        let answer: Response = serde_json::from_str(&answer).unwrap();
        assert!(!answer.ok);
        assert!(answer.message.unwrap().contains("does not know"));
    }
    assert!(ask(&directory, Request::Status).running);

    assert!(ask(&directory, Request::Quit).ok);
    // Asked while the agent is still ending: carried out on the state it
    // leaves, not refused by a process that is on its way out.
    let after = ask(&directory, Request::Resume);
    assert!(after.ok && !after.running, "{after:?}");
    host.join().unwrap().unwrap();
    assert!(!scratch.0.join("run/agent.sock").exists());

    // Nothing runs now: the state on disk answers, and quitting again is
    // refused instead of hanging.
    let stopped = ask(&directory, Request::Status);
    assert!(stopped.ok && !stopped.running);
    assert_eq!(stopped.status.unwrap().roots.len(), 1);
    assert!(!ask(&directory, Request::Quit).ok);

    // Started again, it is one agent again, with what it was told.
    let host = start(&directory, &shown);
    let status = ask(&directory, Request::Status);
    assert!(status.running);
    assert_eq!(
        status.status.unwrap().roots[0].path,
        folder.to_str().unwrap()
    );
    assert!(ask(&directory, Request::RemoveRoot { path: folder }).ok);
    assert!(ask(&directory, Request::Quit).ok);
    host.join().unwrap().unwrap();
}

#[test]
fn a_socket_left_by_an_agent_that_died_does_not_keep_the_next_one_out() {
    let scratch = Scratch::new();
    let directory = StateDir::at(scratch.0.join("state"), scratch.0.join("run"));
    fs::create_dir_all(scratch.0.join("run")).unwrap();
    // What a killed agent leaves: the socket's name, and nobody behind it.
    drop(std::os::unix::net::UnixListener::bind(scratch.0.join("run/agent.sock")).unwrap());

    let stopped = ask(&directory, Request::Status);
    assert!(stopped.ok && !stopped.running);
    let host = start(&directory, &Arc::new(AtomicUsize::new(0)));
    // The name was there before the agent was. Asking while it starts is
    // answered from the state on disk and does not keep it from starting.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ask(&directory, Request::Status).running {
        assert!(Instant::now() < deadline, "the agent did not start");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(ask(&directory, Request::Quit).ok);
    host.join().unwrap().unwrap();
}
