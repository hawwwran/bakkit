// SPDX-License-Identifier: AGPL-3.0-or-later
//! Setting a device up from a terminal, for a session without a display.
//! The window does the same from its first screen.

use std::error::Error;
use std::io::{self, Read, Write};

use bakkit_agent::LoopbackHttp;
use bakkit_agent::agent::{self, HostError, InstanceLock, SecretSource, Server, StateDir};
use bakkit_core::{OsRandom, RecoverySecret};
use bakkit_platform_linux::PortalSecret;

type Outcome = Result<(), Box<dyn Error>>;

fn state_directory() -> Result<StateDir, Box<dyn Error>> {
    StateDir::from_environment().ok_or_else(|| "neither XDG_STATE_HOME nor HOME is set".into())
}

/// Makes this device a device of the account: claims an account nobody has
/// claimed, or enrolls the device with the recovery words on standard
/// input. The keys go into the vault under the keyring's secret; without a
/// keyring nothing is set up.
pub fn set_up(arguments: &[String]) -> Outcome {
    let mut alias = "";
    let mut allow_loopback_http = false;
    let mut url = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "--alias" => alias = rest.next().ok_or("--alias needs a value")?,
            "--allow-loopback-http" => allow_loopback_http = true,
            option if option.starts_with("--") => {
                return Err(format!("unknown option {option}").into());
            }
            value if url.is_none() => url = Some(value),
            _ => return Err("one server address, please".into()),
        }
    }
    let url = url.ok_or("usage: bakkit-desktop --setup [--alias <name>] <server-url>")?;
    // Asked first: without it the keys have nowhere to go, and recovery
    // words that open nothing should not be shown to anyone.
    if let Err(reason) = PortalSecret.secret() {
        return Err(format!("nothing was set up: {reason}").into());
    }

    let directory = state_directory()?;
    // The agent has the database open and would not notice new keys.
    let _lock = InstanceLock::take(&directory).map_err(|error| match error {
        HostError::AlreadyRunning => "Bakkit is running; quit it first (bakkit agent quit)".into(),
        other => Box::<dyn Error>::from(other),
    })?;
    let loopback = if allow_loopback_http {
        LoopbackHttp::Allow
    } else {
        LoopbackHttp::Refuse
    };
    let accounts = agent::open_server(url, loopback, None)?;
    let server = Server {
        accounts: &accounts,
        url,
        allow_loopback_http,
        alias,
    };

    let account = accounts.lookup(alias)?;
    if account.repository_id.is_some() {
        let mut words = zeroize::Zeroizing::new(String::new());
        io::stdin().read_to_string(&mut words)?;
        let recovery = RecoverySecret::parse(&words)?;
        agent::enroll_device(&directory, &PortalSecret, server, &recovery)?;
        eprintln!("This device is enrolled. Start Bakkit to back up.");
        return Ok(());
    }
    let recovery = RecoverySecret::generate(&mut OsRandom);
    // Shown before the claim is sent: an answer that gets lost must not
    // leave a claimed account whose words nobody has seen.
    println!("{}", recovery.words().join(" "));
    io::stdout().flush()?;
    match agent::claim_account(&directory, &PortalSecret, server, &account, &recovery) {
        Ok(()) => {
            eprintln!("The account is claimed. The recovery words above are the only way back to");
            eprintln!("the backups when this device is lost. They are not shown again.");
            Ok(())
        }
        Err(error) => {
            eprintln!("The setup did not finish. If the account turns out to be claimed, run the");
            eprintln!("setup again with the words above on standard input; otherwise they open");
            eprintln!("nothing.");
            Err(error.into())
        }
    }
}
