// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bakkit as a process: the window, the agent it carries, and the two
//! ways of starting without a window.

mod background;

use std::process::ExitCode;
use std::sync::Arc;

use bakkit_agent::LoopbackHttp;
use bakkit_agent::agent::{self, ControlError, HostError, Request, StateDir, Timing};
use bakkit_desktop::app::{self, Signals};
use bakkit_desktop::backend::Backend;
use bakkit_desktop::presence::Presence;
use bakkit_platform_linux::PortalSecret;

const USAGE: &str = "\
Usage:
  bakkit-desktop [--allow-loopback-http]
      Open the window. Closing it leaves Bakkit backing up; Quit, in
      Settings, ends it. Started a second time, shows the first.
  bakkit-desktop --background [--allow-loopback-http]
      The same without the window, which opens when Bakkit is started
      again. Ends with Quit or `bakkit agent quit`.
  bakkit-desktop --setup [--alias <name>] [--allow-loopback-http] <server-url>
      Set this device up from a terminal. For an account nobody has
      claimed, prints the 24 recovery words, once; for an existing
      account, reads them from standard input. Needs the desktop's
      keyring: the device's keys are kept nowhere else.
  bakkit-desktop --version

  --allow-loopback-http is for development: it lets a server on this
  computer be reached without TLS.";

fn main() -> ExitCode {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match arguments.first().map(String::as_str) {
        Some("--version") => {
            println!("bakkit-desktop {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--setup") => background::set_up(&arguments[1..]),
        _ => {
            let mut flag = |name: &str| {
                let before = arguments.len();
                arguments.retain(|argument| argument != name);
                arguments.len() != before
            };
            let background = flag("--background");
            let loopback_http = if flag("--allow-loopback-http") {
                LoopbackHttp::Allow
            } else {
                LoopbackHttp::Refuse
            };
            if !arguments.is_empty() {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            run(background, loopback_http)
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(background: bool, loopback_http: LoopbackHttp) -> Result<(), Box<dyn std::error::Error>> {
    let directory = StateDir::from_environment().ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    let signals = Arc::new(Signals::default());
    let started = Backend::start(
        directory.clone(),
        Arc::new(|| Box::new(PortalSecret)),
        Timing::default(),
        loopback_http,
        Arc::new({
            let signals = Arc::clone(&signals);
            move |signal| signals.notify(signal)
        }),
    );
    let backend = match started {
        Ok(backend) => Arc::new(backend),
        Err(HostError::AlreadyRunning) => {
            // The first one shows itself; this one is done.
            match agent::request(&directory, &Request::Activate) {
                Ok(_) | Err(ControlError::Host(HostError::AlreadyRunning)) => {}
                Err(error) => return Err(error.into()),
            }
            eprintln!("Bakkit is running already.");
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    // The tray and the notifications belong to the process, not to the
    // window: they are there before it and after it.
    let presence = Presence::start(Arc::clone(&backend), Arc::clone(&signals));
    let mut show = !background;
    // The event loop of a process can be made once: after it failed or
    // crashed, this process has an agent and no way to a window.
    let mut window_lost = false;
    loop {
        if !show {
            // No connection to a display is made before a window is
            // asked for: a session without one runs the agent all the
            // same.
            signals.wait();
            if backend.ended() {
                break;
            }
            if !signals.take_activate() {
                continue;
            }
            if window_lost {
                eprintln!(
                    "bakkit: this process cannot show a window any more; backups go on. \
                     Quit it (bakkit agent quit) and start Bakkit again for the window."
                );
                continue;
            }
        }
        // A crash of the window is not the end of the backups: the
        // agent's thread knows nothing of it.
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            app::run(Arc::clone(&backend), Arc::clone(&signals), true)
        }));
        match ran {
            // Quit, or the agent ended and took the window with it.
            Ok(Ok(())) => break,
            Ok(Err(error)) if background => {
                eprintln!("bakkit: the window could not be opened: {error}");
            }
            Ok(Err(error)) => {
                presence.stop();
                backend.stop();
                return Err(error.into());
            }
            Err(_) => eprintln!("bakkit: the window ended unexpectedly; backups go on."),
        }
        show = false;
        window_lost = true;
    }
    presence.stop();
    backend.stop();
    Ok(())
}
