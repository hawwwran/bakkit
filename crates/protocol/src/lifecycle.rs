// SPDX-License-Identifier: AGPL-3.0-or-later
//! What is on its way out of a repository and when
//! (`docs/adr/0010-history-and-protected-deletion.md`). Every deadline is
//! Unix seconds of the server's clock; `LifecycleStatus::server_time` is
//! what to count down from.

use std::fmt;

use serde::Deserialize;

use crate::account::AccountState;
use crate::hex::Hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionState {
    /// Part of the normal history.
    Retained,
    /// Waiting out the deletion-protection delay; readable and recallable.
    Pending,
    /// Recalled by the owner; stays until the owner releases it.
    Held,
    /// Being removed. Not listed; an operation on it answers `TOO_LATE`.
    Purging,
}

/// Why a version is pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalReason {
    /// The retention policy no longer counts it to the normal history.
    Retention,
    /// The same, for a file whose latest version is a deletion.
    SourceDeleted,
    /// The owner asked for its removal.
    Requested,
    /// The owner released a hold and the policy does not keep the version.
    Released,
}

impl fmt::Display for VersionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Retained => "retained",
            Self::Pending => "pending",
            Self::Held => "held",
            Self::Purging => "purging",
        })
    }
}

impl fmt::Display for RemovalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Retention => "retention",
            Self::SourceDeleted => "source_deleted",
            Self::Requested => "requested",
            Self::Released => "released",
        })
    }
}

/// The answer to an operation on one version.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VersionLifecycle {
    pub version_id: Hex<16>,
    pub state: VersionState,
    pub reason: Option<RemovalReason>,
    pub eligible_at: Option<i64>,
    /// Counts every schedule, recall and release of the version.
    pub deletion_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LifecycleStatus {
    pub account_state: AccountState,
    pub generation: u64,
    pub server_time: i64,
    pub policy: LifecyclePolicy,
    /// Set while the account's closure is pending.
    pub closure: Option<ClosureStatus>,
    pub versions: VersionCounts,
    pub bytes: Footprint,
    /// The server's clock jumped and its administrator has not confirmed
    /// it yet: nothing is removed, and deadlines pass without effect.
    pub removal_suspended: bool,
    /// How far the server's record goes: the last commit number it gave
    /// out and the newest event it serves. `None` from a server older than
    /// the fields.
    #[serde(default)]
    pub last_commit_seq: Option<u64>,
    #[serde(default)]
    pub last_event_id: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct LifecyclePolicy {
    pub deletion_protection_days: u32,
    pub retention: RetentionSettings,
}

/// The server's retention policy. A client shows it and cannot set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct RetentionSettings {
    /// False: the server prunes nothing by itself.
    pub enabled: bool,
    pub versions_per_window: u32,
    pub window_seconds: u64,
    pub horizon_days: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ClosureStatus {
    pub generation: u64,
    /// Server time, UTC, `YYYY-MM-DD hh:mm:ss.ffffff`.
    pub scheduled_at: String,
    pub eligible_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct VersionCounts {
    pub retained: u64,
    pub pending: u64,
    pub held: u64,
    pub purging: u64,
    /// The earliest deadline among the pending versions.
    pub next_eligible_at: Option<i64>,
}

/// What the account is charged for. Every stored object is counted once,
/// under the strongest reason it is kept for; `other_bytes` is what no
/// listed version reaches (uploads not yet committed, a repository in
/// quarantine after a claim reset).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Footprint {
    pub retained_bytes: u64,
    pub held_bytes: u64,
    pub pending_bytes: u64,
    pub other_bytes: u64,
    pub stored_bytes: u64,
    pub reserved_bytes: u64,
    /// `None`: the server sets no limit.
    pub quota_bytes: Option<u64>,
}

/// One line of what happened to the account's data. `kind` is a word of
/// the server's (`versions_scheduled`, `version_recalled`,
/// `closure_scheduled` and so on); a client shows kinds it does not know
/// as they are.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LifecycleEvent {
    pub event_id: u64,
    pub kind: String,
    pub reason: Option<RemovalReason>,
    /// Set when the event is about one version.
    pub version_id: Option<Hex<16>>,
    /// How many versions the event sums up.
    pub version_count: u64,
    pub eligible_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EventsPage {
    pub events: Vec<LifecycleEvent>,
    /// Whether to ask again with `after` set to the last `event_id`.
    pub more: bool,
}

/// While a lease is open, the server begins no removal in the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Lease {
    pub lease_id: Hex<16>,
    pub expires_at: i64,
    /// How long from now the lease lasts unless it is renewed. For a
    /// client that does not trust its own clock to match the server's.
    pub lifetime_seconds: u64,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_status_reads_as_the_server_writes_it() {
        let status: LifecycleStatus = serde_json::from_value(json!({
            "account_state": "closure_pending", "generation": 4, "server_time": 1_767_225_600,
            "policy": {"deletion_protection_days": 30, "retention": {
                "enabled": false, "versions_per_window": 10, "window_seconds": 86400, "horizon_days": 30,
            }},
            "closure": {"generation": 1, "scheduled_at": "2026-01-01 00:00:00.000000", "eligible_at": 1_769_817_600},
            "versions": {"retained": 3, "pending": 2, "held": 1, "purging": 0, "next_eligible_at": 1_769_000_000},
            "bytes": {
                "retained_bytes": 10, "held_bytes": 20, "pending_bytes": 30, "other_bytes": 40,
                "stored_bytes": 100, "reserved_bytes": 0, "quota_bytes": 0,
            },
            "removal_suspended": false,
        }))
        .unwrap();
        assert_eq!(status.account_state, AccountState::ClosurePending);
        assert_eq!(status.closure.unwrap().eligible_at, 1_769_817_600);
        assert_eq!(status.versions.next_eligible_at, Some(1_769_000_000));
        assert_eq!(status.bytes.other_bytes, 40);
        assert_eq!((status.last_commit_seq, status.last_event_id), (None, None));
    }

    #[test]
    fn a_status_says_how_far_the_record_goes() {
        let status: LifecycleStatus = serde_json::from_value(json!({
            "account_state": "active", "generation": 0, "server_time": 1_767_225_600,
            "policy": {"deletion_protection_days": 30, "retention": {
                "enabled": true, "versions_per_window": 10, "window_seconds": 86400, "horizon_days": 30,
            }},
            "closure": null,
            "versions": {"retained": 3, "pending": 0, "held": 0, "purging": 0, "next_eligible_at": null},
            "bytes": {
                "retained_bytes": 10, "held_bytes": 0, "pending_bytes": 0, "other_bytes": 0,
                "stored_bytes": 10, "reserved_bytes": 0, "quota_bytes": 0,
            },
            "removal_suspended": false, "last_commit_seq": 7, "last_event_id": 12,
        }))
        .unwrap();
        assert_eq!(
            (status.last_commit_seq, status.last_event_id),
            (Some(7), Some(12))
        );
    }

    /// What a client prints is the word the server sent.
    #[test]
    fn states_and_reasons_print_as_the_server_writes_them() {
        for state in ["retained", "pending", "held", "purging"] {
            let read: VersionState = serde_json::from_value(json!(state)).unwrap();
            assert_eq!(read.to_string(), state);
        }
        for reason in ["retention", "source_deleted", "requested", "released"] {
            let read: RemovalReason = serde_json::from_value(json!(reason)).unwrap();
            assert_eq!(read.to_string(), reason);
        }
    }

    #[test]
    fn an_event_of_an_unknown_kind_is_still_read() {
        let page: EventsPage = serde_json::from_value(json!({
            "events": [{
                "event_id": 9, "kind": "something_new", "reason": "source_deleted", "version_id": null,
                "version_count": 90, "eligible_at": 5, "created_at": 4,
            }],
            "more": false,
        }))
        .unwrap();
        assert_eq!(page.events[0].kind, "something_new");
        assert_eq!(page.events[0].reason, Some(RemovalReason::SourceDeleted));
    }
}
