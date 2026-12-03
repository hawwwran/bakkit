// SPDX-License-Identifier: AGPL-3.0-or-later
//! `bakkit agent`: asking the background agent how it is doing and telling
//! it what to back up. A running agent answers over its socket; without
//! one, what does not need it (selecting folders, pausing, the status as
//! it was left) is done on the agent's state directly.

use std::path::{Path, PathBuf};

use bakkit_agent::agent::{AgentState, Request, Response, StateDir, Status, request};

use crate::access::Outcome;
use crate::utc::utc;

pub fn agent(command: &[&str]) -> Outcome {
    let absolute = |path: &str| -> Result<PathBuf, std::io::Error> {
        Ok(std::env::current_dir()?.join(Path::new(path)))
    };
    let request_of = match command {
        ["status"] => Request::Status,
        ["pause"] => Request::Pause,
        ["resume"] => Request::Resume,
        ["rescan"] => Request::Rescan,
        ["quit"] => Request::Quit,
        ["add-root", path] => Request::AddRoot {
            path: absolute(path)?,
        },
        ["remove-root", path] => Request::RemoveRoot {
            path: absolute(path)?,
        },
        ["confirm-empty-root", path] => Request::ConfirmEmptyRoot {
            path: absolute(path)?,
        },
        ["dismiss", kind] => Request::Dismiss {
            kind: (*kind).to_owned(),
        },
        _ => return Err("see `bakkit` for the agent commands".into()),
    };
    let directory = StateDir::from_environment().ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    let response = request(&directory, &request_of)?;
    if !response.ok {
        return Err(response
            .message
            .unwrap_or_else(|| "the agent refused".to_owned())
            .into());
    }
    match (&request_of, &response) {
        (
            Request::Status,
            Response {
                status: Some(status),
                running,
                ..
            },
        ) => {
            print_status(status, *running);
        }
        (
            Request::AddRoot { .. },
            Response {
                message: Some(path),
                ..
            },
        ) => {
            println!("selected: {path}");
        }
        (
            Request::RemoveRoot { .. },
            Response {
                message: Some(path),
                ..
            },
        ) => {
            println!("no longer backed up: {path}");
            println!("Its versions stay on the server as they are.");
        }
        (
            Request::ConfirmEmptyRoot { .. },
            Response {
                message: Some(path),
                ..
            },
        ) => {
            println!("confirmed empty: {path}");
            println!("Its files are recorded as deleted. Their versions stay in the history.");
        }
        _ => {}
    }
    Ok(())
}

fn print_status(status: &Status, running: bool) {
    // Without an agent, only a state that is written down is one: whether
    // the keyring opens or the server answers, nobody knows.
    let on_disk = matches!(
        status.state,
        AgentState::InitialSetup
            | AgentState::ClosurePending
            | AgentState::AccessRevoked
            | AgentState::Paused
    );
    println!("agent: {}", if running { "running" } else { "not running" });
    if running || on_disk {
        println!("state: {}", status.state);
    }
    if let Some(detail) = &status.detail {
        println!("detail: {detail}");
    }
    if let Some(server) = &status.server_url {
        println!("server: {server}");
        println!("alias: {}", status.alias.as_deref().unwrap_or_default());
    }
    for root in &status.roots {
        let note = match (&root.unavailable, root.waiting_for_rescan) {
            (Some(reason), _) => format!("unavailable: {reason}"),
            (None, true) => "waiting for a rescan".to_owned(),
            (None, false) => "watched".to_owned(),
        };
        println!("root: {}\t{} files\t{note}", root.path, root.files);
    }
    println!("queued_paths: {}", status.queued_paths);
    println!(
        "spool: {} versions, {} of {} bytes",
        status.spooled_versions, status.spool_bytes, status.spool_budget
    );
    match (status.last_commit_seq, status.last_commit_at) {
        (Some(commit), Some(at)) => println!("last_commit: {commit} at {} (this device)", utc(at)),
        _ => println!("last_commit: none"),
    }
    println!("pending_versions: {}", status.pending_versions);
    if let Some(at) = status.next_removal_at {
        println!("next_removal: {} (server)", utc(at));
    }
    for issue in &status.issues {
        let subject = if issue.subject.is_empty() {
            String::new()
        } else {
            format!(" {}", issue.subject)
        };
        println!(
            "issue: {}{subject}: {} (since {}, seen {} times)",
            issue.kind,
            issue.detail,
            utc(issue.first_seen),
            issue.count
        );
    }
}
