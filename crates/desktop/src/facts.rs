// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the screens are allowed to say (ADR 0012, section 4). The agent's
//! status and the server's lifecycle answer go in; headlines, banners and
//! lines come out. No widget is involved, so the rules are tested as
//! sentences.
//!
//! The rule everything else follows from: a success is only said when it
//! is true of every selected folder, and a problem is never covered by a
//! success next to it.

use bakkit_agent::agent::{AgentState, Issue, RootStatus, Status, issue};
use bakkit_protocol::{AccountState, Footprint, LifecycleStatus};

use crate::icons::Icon;
use crate::text::{self, Clock, Lang};
use crate::theme::Tone;

/// What the one button of a headline or a banner does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    SetUp,
    RecoverAccess,
    AddFolder,
    BackUpNow,
    Resume,
    /// Ask the keyring and the server again.
    Retry,
    ReviewProblems,
    ReviewStorage,
    ReviewPending,
    ReviewClosure,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Headline {
    pub tone: Tone,
    pub icon: Icon,
    pub title: String,
    pub lines: Vec<String>,
    pub action: Option<Action>,
}

/// Whether "Your files are backed up" is true: every selected folder was
/// looked through while it was available, nothing waits on this device,
/// and the server confirmed a commit.
pub fn protected(status: &Status) -> bool {
    status.state == AgentState::IdleProtected
        && !status.roots.is_empty()
        && status
            .roots
            .iter()
            .all(|root| root.unavailable.is_none() && !root.waiting_for_rescan)
        && status.queued_paths == 0
        && status.spooled_versions == 0
        && status.last_commit_at.is_some()
        && !status.issues.iter().any(is_problem)
}

/// An issue that means some file is not backed up or cannot be, as
/// opposed to a notice of something that happened.
pub fn is_problem(issue: &Issue) -> bool {
    !matches!(
        issue.kind.as_str(),
        issue::MISSED_VERSIONS
            | issue::VERSIONS_LEAVING
            | issue::WATCH_LIMIT
            | issue::SERVER_WENT_BACK
    )
}

pub fn headline(lang: Lang, clock: &Clock, status: &Status) -> Headline {
    let mut lines = Vec::new();
    let detail = |lines: &mut Vec<String>| lines.extend(status.detail.clone());
    let problems = status
        .issues
        .iter()
        .filter(|issue| is_problem(issue))
        .count() as u64;
    let waiting = status.queued_paths + status.spooled_versions;
    let (tone, icon, title, action) = match status.state {
        AgentState::InitialSetup => {
            lines.push(text::not_set_up_detail(lang).to_owned());
            (
                Tone::Neutral,
                Icon::Shield,
                text::not_set_up(lang),
                Some(Action::SetUp),
            )
        }
        AgentState::Locked => {
            detail(&mut lines);
            lines.push(text::nothing_backed_up_meanwhile(lang).to_owned());
            (
                Tone::Attention,
                Icon::Lock,
                text::locked(lang),
                Some(Action::Retry),
            )
        }
        AgentState::AccessRevoked => {
            detail(&mut lines);
            lines.push(text::backups_kept(lang).to_owned());
            (
                Tone::Bad,
                Icon::Problem,
                text::access_revoked(lang),
                Some(Action::RecoverAccess),
            )
        }
        AgentState::ClosurePending => {
            lines.push(text::closure_stops_backups(lang).to_owned());
            (
                Tone::Bad,
                Icon::Warning,
                text::closure_pending(lang),
                Some(Action::ReviewClosure),
            )
        }
        AgentState::CorruptionDetected => {
            detail(&mut lines);
            (
                Tone::Bad,
                Icon::Problem,
                text::corruption(lang),
                Some(Action::ReviewProblems),
            )
        }
        AgentState::QuotaBlocked => {
            lines.extend(detail_of(status, issue::QUOTA));
            lines.push(text::backups_kept(lang).to_owned());
            (
                Tone::Bad,
                Icon::Problem,
                text::quota_blocked(lang),
                Some(Action::ReviewStorage),
            )
        }
        AgentState::Error => {
            lines.extend(detail_of(status, issue::ERROR));
            (
                Tone::Bad,
                Icon::Problem,
                text::error(lang),
                Some(Action::Retry),
            )
        }
        AgentState::Paused => {
            if waiting > 0 {
                lines.push(text::changes_waiting(lang, waiting));
            }
            (
                Tone::Attention,
                Icon::Pause,
                text::paused(lang),
                Some(Action::Resume),
            )
        }
        AgentState::Offline => {
            detail(&mut lines);
            lines.push(if status.spooled_versions > 0 {
                text::kept_on_device(lang, status.spooled_versions)
            } else {
                text::will_retry(lang).to_owned()
            });
            (
                Tone::Attention,
                Icon::Offline,
                text::offline(lang),
                Some(Action::Retry),
            )
        }
        AgentState::Scanning => (Tone::Working, Icon::Sync, text::scanning(lang), None),
        AgentState::Uploading => {
            lines.push(text::changes_waiting(lang, waiting));
            // Said for as long as it is true, also while other files are
            // being sent: a headline that changes with every file is not
            // read.
            if problems > 0 {
                lines.insert(0, text::problems_count(lang, problems));
                (
                    Tone::Attention,
                    Icon::Warning,
                    text::not_everything(lang),
                    Some(Action::ReviewProblems),
                )
            } else {
                (Tone::Working, Icon::Sync, text::uploading(lang), None)
            }
        }
        AgentState::IdleProtected => idle(lang, status, problems, &mut lines),
    };
    if let Some(working_on) = &status.working_on {
        lines.push(text::reading(
            lang,
            &working_on.path,
            working_on.read,
            working_on.size,
        ));
    }
    if let Some(at) = status.last_commit_at {
        lines.push(text::last_backup(lang, clock, at));
    } else if status.state != AgentState::InitialSetup {
        lines.push(text::no_backup_yet(lang).to_owned());
    }
    Headline {
        tone,
        icon,
        title: title.to_owned(),
        lines,
        action,
    }
}

/// The idle agent: protected only if that is true of every folder.
fn idle(
    lang: Lang,
    status: &Status,
    problems: u64,
    lines: &mut Vec<String>,
) -> (Tone, Icon, &'static str, Option<Action>) {
    if status.roots.is_empty() {
        lines.push(text::no_folder_detail(lang).to_owned());
        return (
            Tone::Neutral,
            Icon::Folder,
            text::no_folder(lang),
            Some(Action::AddFolder),
        );
    }
    let unavailable = status
        .roots
        .iter()
        .filter(|root| root.unavailable.is_some())
        .count() as u64;
    if unavailable > 0 {
        lines.push(text::folders_unavailable(lang, unavailable));
        lines.push(text::backups_kept(lang).to_owned());
        return (
            Tone::Attention,
            Icon::Warning,
            text::not_everything(lang),
            Some(Action::ReviewProblems),
        );
    }
    if problems > 0 {
        lines.push(text::problems_count(lang, problems));
        return (
            Tone::Attention,
            Icon::Warning,
            text::not_everything(lang),
            Some(Action::ReviewProblems),
        );
    }
    if !protected(status) {
        // Idle with nothing committed: folders without a file in them.
        return (
            Tone::Neutral,
            Icon::Folder,
            text::nothing_to_back_up(lang),
            Some(Action::BackUpNow),
        );
    }
    (
        Tone::Good,
        Icon::Check,
        text::protected(lang),
        Some(Action::BackUpNow),
    )
}

fn detail_of(status: &Status, kind: &str) -> Option<String> {
    status
        .issues
        .iter()
        .find(|issue| issue.kind == kind)
        .map(|issue| issue.detail.clone())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Banner {
    pub tone: Tone,
    pub icon: Icon,
    pub title: String,
    pub detail: String,
    pub action: Action,
}

/// What every screen shows above its content: a closure, and versions
/// that wait to be removed. Routine retention is one line, not an alarm.
pub fn banners(
    lang: Lang,
    clock: &Clock,
    status: &Status,
    lifecycle: Option<&LifecycleStatus>,
) -> Vec<Banner> {
    let mut banners = Vec::new();
    let closing = lifecycle
        .is_some_and(|lifecycle| lifecycle.account_state == AccountState::ClosurePending)
        || status.state == AgentState::ClosurePending;
    if closing {
        let detail = lifecycle
            .and_then(|lifecycle| lifecycle.closure.as_ref())
            .map_or_else(
                || text::closure_stops_backups(lang).to_owned(),
                |closure| text::closure_not_before(lang, clock, closure.eligible_at),
            );
        banners.push(Banner {
            tone: Tone::Bad,
            icon: Icon::Warning,
            title: text::closure_pending(lang).to_owned(),
            detail,
            action: Action::ReviewClosure,
        });
        // The versions go with the account: one banner says it all.
        return banners;
    }
    // The server's count when it is known; the agent's last sight of it
    // otherwise.
    let (pending, next) = lifecycle.map_or(
        (status.pending_versions, status.next_removal_at),
        |lifecycle| {
            (
                lifecycle.versions.pending + lifecycle.versions.purging,
                lifecycle.versions.next_eligible_at,
            )
        },
    );
    if pending > 0 {
        banners.push(Banner {
            tone: Tone::Attention,
            icon: Icon::Clock,
            title: text::versions_pending(lang, pending),
            detail: next.map_or_else(
                || text::pending_explained(lang).to_owned(),
                |at| text::first_not_before(lang, clock, at),
            ),
            action: Action::ReviewPending,
        });
    }
    banners
}

#[derive(Debug, Clone, PartialEq)]
pub struct Capacity {
    /// `None` without a quota: there is nothing to be a share of.
    pub shares: Option<Shares>,
    pub summary: String,
    pub lines: Vec<String>,
}

/// Shares of the quota, zero to one; together at most one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shares {
    pub stored: f32,
    pub reserved: f32,
}

/// The account's storage. Pending and held bytes are parts of what is
/// stored and are named as such, never added on top; freeing space is not
/// promised before it happened.
pub fn capacity(lang: Lang, bytes: &Footprint) -> Capacity {
    let shares = bytes.quota_bytes.map(|quota| {
        let quota = quota.max(1) as f64;
        let stored = (bytes.stored_bytes as f64 / quota).min(1.0);
        let reserved = (bytes.reserved_bytes as f64 / quota).min(1.0 - stored);
        Shares {
            stored: stored as f32,
            reserved: reserved as f32,
        }
    });
    let mut lines = Vec::new();
    if let Some(quota) = bytes.quota_bytes {
        let free = quota
            .saturating_sub(bytes.stored_bytes)
            .saturating_sub(bytes.reserved_bytes);
        lines.push(text::capacity_free(lang, free));
    }
    if bytes.reserved_bytes > 0 {
        lines.push(text::capacity_reserved(lang, bytes.reserved_bytes));
    }
    if bytes.pending_bytes > 0 {
        lines.push(text::capacity_pending(lang, bytes.pending_bytes));
    }
    if bytes.held_bytes > 0 {
        lines.push(text::capacity_held(lang, bytes.held_bytes));
    }
    Capacity {
        shares,
        summary: bytes.quota_bytes.map_or_else(
            || text::capacity_unlimited(lang, bytes.stored_bytes),
            |quota| text::capacity_used(lang, bytes.stored_bytes, quota),
        ),
        lines,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RootLine {
    pub tone: Tone,
    pub icon: Icon,
    pub state: String,
    pub detail: Option<String>,
}

pub fn root_line(lang: Lang, root: &RootStatus) -> RootLine {
    if let Some(reason) = &root.unavailable {
        return RootLine {
            tone: Tone::Attention,
            icon: Icon::Warning,
            state: text::folder_unavailable(lang).to_owned(),
            detail: Some(reason.clone()),
        };
    }
    if root.waiting_for_rescan {
        return RootLine {
            tone: Tone::Working,
            icon: Icon::Sync,
            state: text::folder_waiting(lang).to_owned(),
            detail: None,
        };
    }
    RootLine {
        tone: Tone::Good,
        icon: Icon::Check,
        state: text::files(lang, root.files),
        detail: None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueLine {
    pub tone: Tone,
    pub icon: Icon,
    pub title: String,
    pub detail: String,
    /// The agent's name for the kind of issue: what a user quotes when
    /// asking for help.
    pub code: String,
    /// A notice goes when it was read; a problem goes when it is solved.
    pub dismissable: bool,
    pub action: Option<Action>,
}

pub fn issue_line(lang: Lang, issue: &Issue) -> IssueLine {
    let problem = is_problem(issue);
    let (tone, icon) = match issue.kind.as_str() {
        issue::QUOTA | issue::ERROR | issue::SPOOL_DAMAGED | issue::SERVER_WENT_BACK => {
            (Tone::Bad, Icon::Problem)
        }
        _ if problem => (Tone::Attention, Icon::Warning),
        _ => (Tone::Neutral, Icon::Info),
    };
    let action = match issue.kind.as_str() {
        issue::QUOTA => Some(Action::ReviewStorage),
        issue::VERSIONS_LEAVING => Some(Action::ReviewPending),
        issue::ERROR | issue::FILE_FAILED | issue::ROOT_UNAVAILABLE => Some(Action::Retry),
        _ => None,
    };
    let mut detail = issue.detail.clone();
    if !issue.subject.is_empty() {
        detail = format!("{}: {detail}", issue.subject);
    }
    if issue.kind == issue::QUOTA {
        detail = format!("{detail}. {}", text::quota_explained(lang));
    }
    IssueLine {
        tone,
        icon,
        title: text::issue_title(lang, &issue.kind).to_owned(),
        detail,
        code: issue.kind.clone(),
        dismissable: !problem,
        action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bakkit_agent::agent::WorkingOn;

    const CLOCK: Clock = Clock::fixed(1_796_300_000, 3600);

    fn root(path: &str) -> RootStatus {
        RootStatus {
            id: String::new(),
            path: path.to_owned(),
            files: 12,
            waiting_for_rescan: false,
            unavailable: None,
        }
    }

    fn idle() -> Status {
        Status {
            state: AgentState::IdleProtected,
            detail: None,
            server_url: Some("https://backup.example.org/bakkit".to_owned()),
            alias: Some("desk".to_owned()),
            roots: vec![root("/home/u/Documents"), root("/home/u/Pictures")],
            queued_paths: 0,
            spooled_versions: 0,
            spool_bytes: 0,
            spool_budget: 1 << 30,
            last_commit_seq: Some(41),
            last_commit_at: Some(1_796_299_000),
            pending_versions: 0,
            next_removal_at: None,
            issues: Vec::new(),
            keys_open: true,
            working_on: None,
        }
    }

    fn an_issue(kind: &str) -> Issue {
        Issue {
            kind: kind.to_owned(),
            subject: String::new(),
            detail: "what the agent said".to_owned(),
            first_seen: 1_796_290_000,
            last_seen: 1_796_299_500,
            count: 2,
        }
    }

    /// DESIGN.md: "Your files are backed up" only when all selected
    /// accessible roots are actually committed.
    #[test]
    fn backed_up_is_only_said_when_it_is_true_of_every_folder() {
        let said = |status: &Status| headline(Lang::En, &CLOCK, status).title;
        let good = text::protected(Lang::En);
        assert_eq!(said(&idle()), good);
        assert!(protected(&idle()));

        let mut one_waits = idle();
        one_waits.queued_paths = 1;
        let mut in_spool = idle();
        in_spool.spooled_versions = 1;
        let mut unscanned = idle();
        unscanned.roots[1].waiting_for_rescan = true;
        let mut unavailable = idle();
        unavailable.roots[0].unavailable = Some("the drive is not there".to_owned());
        let mut never_committed = idle();
        never_committed.last_commit_at = None;
        let mut no_folder = idle();
        no_folder.roots.clear();
        let mut a_file_failed = idle();
        a_file_failed.issues.push(an_issue(issue::FILE_FAILED));
        for (what, status) in [
            ("a queued path", one_waits),
            ("a spooled version", in_spool),
            ("a folder not scanned", unscanned),
            ("a folder unavailable", unavailable),
            ("no commit", never_committed),
            ("no folder", no_folder),
            ("a failed file", a_file_failed),
        ] {
            assert!(!protected(&status), "{what}");
            assert_ne!(said(&status), good, "{what}");
        }
        for state in [
            AgentState::Scanning,
            AgentState::Uploading,
            AgentState::Offline,
            AgentState::Paused,
            AgentState::Locked,
            AgentState::Error,
            AgentState::QuotaBlocked,
            AgentState::ClosurePending,
            AgentState::AccessRevoked,
            AgentState::CorruptionDetected,
            AgentState::InitialSetup,
        ] {
            let status = Status { state, ..idle() };
            assert!(!protected(&status), "{state}");
            assert_ne!(said(&status), good, "{state}");
        }

        // A notice is not a problem: what was missed is in the past.
        let mut noticed = idle();
        noticed.issues.push(an_issue(issue::MISSED_VERSIONS));
        assert_eq!(said(&noticed), good);
    }

    /// DESIGN.md: high-priority errors cannot be overwritten by cosmetic
    /// success.
    #[test]
    fn a_problem_is_not_covered_by_work_going_on_or_done() {
        let mut waiting_for_retry = Status {
            state: AgentState::Uploading,
            queued_paths: 1,
            ..idle()
        };
        waiting_for_retry
            .issues
            .push(an_issue(issue::FILE_UNREADABLE));
        let said = headline(Lang::En, &CLOCK, &waiting_for_retry);
        assert_eq!(said.tone, Tone::Attention);
        assert_eq!(said.action, Some(Action::ReviewProblems));

        // Also while another file is being read: the reading is a line
        // below the problem, not in its place.
        waiting_for_retry.working_on = Some(WorkingOn {
            path: "/home/u/Documents/a.bin".to_owned(),
            size: 10,
            read: 5,
        });
        let said = headline(Lang::En, &CLOCK, &waiting_for_retry);
        assert_eq!(said.tone, Tone::Attention);
        assert!(said.lines.iter().any(|line| line.contains("a.bin")));

        let full = Status {
            state: AgentState::QuotaBlocked,
            issues: vec![an_issue(issue::QUOTA)],
            ..idle()
        };
        let said = headline(Lang::En, &CLOCK, &full);
        assert_eq!(said.tone, Tone::Bad);
        assert!(said.lines.iter().any(|line| line == "what the agent said"));
        assert!(
            said.lines
                .iter()
                .any(|line| line == text::backups_kept(Lang::En))
        );
        assert!(!issue_line(Lang::En, &full.issues[0]).dismissable);
        assert!(issue_line(Lang::En, &an_issue(issue::MISSED_VERSIONS)).dismissable);
    }

    #[test]
    fn a_closure_is_one_banner_and_pending_versions_another() {
        let mut status = idle();
        assert!(banners(Lang::En, &CLOCK, &status, None).is_empty());

        status.pending_versions = 3;
        status.next_removal_at = Some(1_796_900_000);
        let shown = banners(Lang::En, &CLOCK, &status, None);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].action, Action::ReviewPending);
        // "May be removed after", never "removed".
        assert!(
            shown[0].detail.contains("not before"),
            "{}",
            shown[0].detail
        );
        assert!(shown[0].detail.contains("UTC"), "{}", shown[0].detail);

        status.state = AgentState::ClosurePending;
        let shown = banners(Lang::En, &CLOCK, &status, None);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].action, Action::ReviewClosure);
    }

    #[test]
    fn pending_and_held_bytes_are_parts_of_what_is_stored() {
        let bytes = Footprint {
            retained_bytes: 500,
            held_bytes: 100,
            pending_bytes: 200,
            other_bytes: 0,
            stored_bytes: 800,
            reserved_bytes: 100,
            quota_bytes: Some(1000),
        };
        let shown = capacity(Lang::En, &bytes);
        let shares = shown.shares.unwrap();
        assert!((shares.stored - 0.8).abs() < 1e-6);
        assert!((shares.reserved - 0.1).abs() < 1e-6);
        assert_eq!(shown.lines[0], text::capacity_free(Lang::En, 100));

        // More stored than the quota allows (the quota was lowered): the
        // bar is full and nothing is negative.
        let over = Footprint {
            stored_bytes: 1500,
            reserved_bytes: 300,
            ..bytes
        };
        let shown = capacity(Lang::En, &over);
        let shares = shown.shares.unwrap();
        assert!((shares.stored - 1.0).abs() < 1e-6);
        assert!(shares.reserved.abs() < 1e-6);
        assert_eq!(shown.lines[0], text::capacity_free(Lang::En, 0));

        // No quota: what is used, and nothing said to be free.
        let unlimited = Footprint {
            quota_bytes: None,
            pending_bytes: 0,
            held_bytes: 0,
            reserved_bytes: 0,
            ..bytes
        };
        let shown = capacity(Lang::En, &unlimited);
        assert_eq!(shown.shares, None);
        assert_eq!(shown.summary, "800 B used, no limit");
        assert!(shown.lines.is_empty());
    }

    #[test]
    fn every_sentence_exists_in_both_languages() {
        let mut status = idle();
        status.issues.push(an_issue(issue::FILE_FAILED));
        status.roots[0].unavailable = Some("x".to_owned());
        for state in [
            AgentState::InitialSetup,
            AgentState::Locked,
            AgentState::AccessRevoked,
            AgentState::ClosurePending,
            AgentState::CorruptionDetected,
            AgentState::QuotaBlocked,
            AgentState::Error,
            AgentState::Paused,
            AgentState::Offline,
            AgentState::Scanning,
            AgentState::Uploading,
            AgentState::IdleProtected,
        ] {
            let status = Status {
                state,
                ..status.clone()
            };
            let english = headline(Lang::En, &CLOCK, &status);
            let czech = headline(Lang::Cs, &CLOCK, &status);
            assert_ne!(english.title, czech.title, "{state}");
            assert_eq!(english.action, czech.action);
        }
    }
}
