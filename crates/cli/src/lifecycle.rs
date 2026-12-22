// SPDX-License-Identifier: AGPL-3.0-or-later
//! The commands about what leaves a repository and when: the status, the
//! event list, and the owner's operations on one version and on the
//! account's closure (`docs/adr/0010-history-and-protected-deletion.md`).
//!
//! None of them removes anything at once. The most a command can ask for is
//! the start of the server's delay, and the time it prints is the server's.

use std::error::Error;

use bakkit_agent::{AccountClient, FetchError};
use bakkit_core::AccountId;
use bakkit_protocol::{Credential, Hex, VersionLifecycle};

use crate::access::{Outcome, as_owner, open_for_reading};
use crate::arguments::Arguments;
use crate::utc::{utc, utc_or_dash};

pub fn status(arguments: &Arguments, server_url: &str) -> Outcome {
    open_for_reading(arguments, server_url, |connection, _| {
        let status = connection.lifecycle()?;
        println!("account_state: {}", status.account_state);
        println!("server_time: {}", utc(status.server_time));
        println!(
            "deletion_protection_days: {}",
            status.policy.deletion_protection_days
        );
        let retention = status.policy.retention;
        println!("retention_enabled: {}", yes_or_no(retention.enabled));
        if retention.enabled {
            println!(
                "retention_versions_per_window: {}",
                retention.versions_per_window
            );
            println!("retention_window_seconds: {}", retention.window_seconds);
            println!("retention_horizon_days: {}", retention.horizon_days);
        }
        if let Some(closure) = &status.closure {
            println!("closure_removal_not_before: {}", utc(closure.eligible_at));
        }
        println!("versions_retained: {}", status.versions.retained);
        println!("versions_pending: {}", status.versions.pending);
        println!("versions_held: {}", status.versions.held);
        println!("versions_being_removed: {}", status.versions.purging);
        println!(
            "next_removal_not_before: {}",
            utc_or_dash(status.versions.next_eligible_at)
        );
        println!("retained_bytes: {}", status.bytes.retained_bytes);
        println!("held_bytes: {}", status.bytes.held_bytes);
        println!("pending_bytes: {}", status.bytes.pending_bytes);
        println!("other_bytes: {}", status.bytes.other_bytes);
        println!("stored_bytes: {}", status.bytes.stored_bytes);
        println!("reserved_bytes: {}", status.bytes.reserved_bytes);
        match status.bytes.quota_bytes {
            Some(quota) => println!("quota_bytes: {quota}"),
            None => println!("quota_bytes: none"),
        }
        println!("removal_suspended: {}", yes_or_no(status.removal_suspended));
        if status.removal_suspended {
            eprintln!("The server's clock jumped and its administrator has not confirmed it yet.");
            eprintln!("Until then the server removes nothing, whatever the times above say.");
        }
        Ok(())
    })
}

pub fn events(arguments: &Arguments, server_url: &str) -> Outcome {
    let after = arguments.after.unwrap_or(0);
    open_for_reading(arguments, server_url, |connection, _| {
        for event in connection.events_after(after)? {
            println!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                event.event_id,
                utc(event.created_at),
                event.kind,
                dash_or(event.reason),
                dash_or(event.version_id),
                event.version_count,
                utc_or_dash(event.eligible_at),
            );
        }
        Ok(())
    })
}

pub fn remove_version(arguments: &Arguments, server_url: &str, version_id: &str) -> Outcome {
    on_version(
        arguments,
        server_url,
        version_id,
        AccountClient::schedule_removal,
    )
}

pub fn recall(arguments: &Arguments, server_url: &str, version_id: &str) -> Outcome {
    on_version(
        arguments,
        server_url,
        version_id,
        AccountClient::recall_version,
    )
}

pub fn release(arguments: &Arguments, server_url: &str, version_id: &str) -> Outcome {
    on_version(
        arguments,
        server_url,
        version_id,
        AccountClient::release_hold,
    )
}

pub fn close_account(arguments: &Arguments, server_url: &str) -> Outcome {
    // What the owner signs is the delay they were told, so that nobody
    // closes an account believing in another one.
    let delay_days = arguments.delay_days.ok_or(
        "close-account needs --delay-days <days>: the server's deletion_protection_days, \
         which `bakkit capabilities` shows",
    )?;
    as_owner(arguments, server_url, |client, account_id, management| {
        let scheduled = client
            .schedule_closure(account_id, management, delay_days)
            .map_err(explained(ALREADY_CLOSING))?;
        println!("account_state: closure_pending");
        println!("removal_not_before: {}", utc_or_dash(scheduled.eligible_at));
        eprintln!("Backups have stopped and every device key is revoked. Nothing is removed");
        eprintln!("before the time above; until then history and restore work as before and");
        eprintln!("`bakkit cancel-closure` takes this back.");
        Ok(())
    })
}

pub fn cancel_closure(arguments: &Arguments, server_url: &str) -> Outcome {
    as_owner(arguments, server_url, |client, account_id, management| {
        client
            .cancel_closure(account_id, management)
            .map_err(explained(NOT_CLOSING))?;
        println!("account_state: active");
        eprintln!("The account is active again with its history as it was. The device keys");
        eprintln!("the closure revoked stay revoked: a device has to be enrolled again before");
        eprintln!("it can back up.");
        Ok(())
    })
}

fn on_version(
    arguments: &Arguments,
    server_url: &str,
    version_id: &str,
    operation: impl FnOnce(
        &AccountClient,
        AccountId,
        &Credential,
        Hex<16>,
    ) -> Result<VersionLifecycle, FetchError>,
) -> Outcome {
    let version_id: Hex<16> = version_id
        .parse()
        .map_err(|_| "a version ID is 32 lowercase hex digits, as `bakkit history` prints it")?;
    as_owner(arguments, server_url, |client, account_id, management| {
        let version =
            operation(client, account_id, management, version_id).map_err(explained(CLOSING))?;
        println!("version: {}", version.version_id);
        println!("state: {}", version.state);
        println!("reason: {}", dash_or(version.reason));
        println!("removal_not_before: {}", utc_or_dash(version.eligible_at));
        Ok(())
    })
}

/// What `ACCOUNT_STATE_FORBIDS` means depends on what was asked.
const CLOSING: &str = "the account is closing, and one version is not changed while it does; \
                       cancel the closure first (`bakkit status` shows whether it still can be)";
const ALREADY_CLOSING: &str =
    "a closure is pending already; `bakkit status` shows when its delay ends";
const NOT_CLOSING: &str = "no closure is pending; `bakkit status` shows the account's state";

/// The server's refusals of the owner's operations, for someone at a terminal.
fn explained(state_forbids: &'static str) -> impl Fn(FetchError) -> Box<dyn Error> {
    move |error| {
        let FetchError::Refused { code, .. } = &error else {
            return error.into();
        };
        match code.as_str() {
            "TOO_LATE" => "the server has begun the removal, and that cannot be stopped".into(),
            "VERSION_NOT_FOUND" => "the repository has no version with this ID".into(),
            "VERSION_HELD" => {
                "the version is held; release the hold before asking for its removal".into()
            }
            "VERSION_NOT_PENDING" => {
                "the version is part of the normal history; there is nothing to recall".into()
            }
            "ACCOUNT_STATE_FORBIDS" => state_forbids.into(),
            "POLICY_MISMATCH" => "--delay-days is not the server's deletion protection delay; \
                                  `bakkit capabilities` shows it"
                .into(),
            "STALE_STATE" => "the account changed while this ran; run it again".into(),
            _ => error.into(),
        }
    }
}

fn yes_or_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn dash_or(value: Option<impl ToString>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| value.to_string())
}
