// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bakkit outside its window (ADR 0012, section 7): what the tray item
//! shows and offers, and when a notification is due. Both are made of the
//! agent's status alone, so they hold without a window and say what the
//! window's headline says.
//!
//! The rules here are pure. [`Presence`] is the thread that applies them
//! once a second for as long as the process runs.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use bakkit_agent::agent::{AgentState, Request, Status, issue};
use bakkit_platform_linux::{Notice, Notifier, Tray, TrayEntry, TrayIcon, TrayLook};

use crate::app::Signals;
use crate::backend::Backend;
use crate::effects;
use crate::facts::{self, Action};
use crate::icons::Icon;
use crate::text::{self, Clock, Lang};
use crate::theme::Tone;

/// What an entry of the tray's menu asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Open,
    BackUpNow,
    Pause,
    Resume,
    /// Open the window where this is dealt with.
    Review(Action),
    Quit,
}

pub fn tray_look(lang: Lang, clock: &Clock, status: &Status) -> TrayLook<Command> {
    let headline = facts::headline(lang, clock, status);
    let icon = match (headline.tone, headline.icon) {
        (_, Icon::Pause) => TrayIcon::Paused,
        (_, Icon::Offline) => TrayIcon::Offline,
        (Tone::Bad, _) => TrayIcon::Problem,
        (Tone::Attention, _) => TrayIcon::Attention,
        (Tone::Working, _) => TrayIcon::Working,
        (Tone::Good, _) => TrayIcon::Protected,
        // Nothing to back up yet: the basket without anything in it.
        (Tone::Neutral, _) => TrayIcon::Setup,
    };
    let entry = |label: &str, command| TrayEntry::Command {
        label: label.to_owned(),
        command,
    };
    let mut entries = vec![
        TrayEntry::Separator,
        entry(text::tray_open(lang), Command::Open),
    ];
    match status.state {
        AgentState::InitialSetup => entries.push(entry(
            text::action(lang, Action::SetUp),
            Command::Review(Action::SetUp),
        )),
        AgentState::AccessRevoked => entries.push(entry(
            text::action(lang, Action::RecoverAccess),
            Command::Review(Action::RecoverAccess),
        )),
        // DESIGN.md: a pending closure replaces the backup actions, which
        // would mislead, with the way to review it.
        AgentState::ClosurePending => entries.push(entry(
            text::tray_review_closure(lang),
            Command::Review(Action::ReviewClosure),
        )),
        AgentState::Paused => {
            entries.push(entry(text::action(lang, Action::Resume), Command::Resume))
        }
        _ => {
            entries.push(entry(
                text::action(lang, Action::BackUpNow),
                Command::BackUpNow,
            ));
            entries.push(entry(text::pause(lang), Command::Pause));
        }
    }
    if status.pending_versions > 0 && status.state != AgentState::ClosurePending {
        entries.push(entry(
            text::tray_review_pending(lang),
            Command::Review(Action::ReviewPending),
        ));
    }
    entries.push(TrayEntry::Separator);
    entries.push(entry(text::quit(lang), Command::Quit));
    TrayLook {
        icon,
        status: headline.title,
        entries,
        on_click: Command::Open,
    }
}

/// What a notification is about. One notification per subject stands at
/// a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Subject {
    Locked,
    AccessRevoked,
    Closure,
    Corruption,
    Quota,
    Error,
    NotEverything,
    MissedVersions,
    ServerWentBack,
    PendingRemoval,
}

impl Subject {
    const fn id(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::AccessRevoked => "access-revoked",
            Self::Closure => "closure",
            Self::Corruption => "corruption",
            Self::Quota => "quota",
            Self::Error => "error",
            Self::NotEverything => "not-everything",
            Self::MissedVersions => "missed-versions",
            Self::ServerWentBack => "server-went-back",
            Self::PendingRemoval => "pending-removal",
        }
    }

    /// How long it has to be true before anybody is told. A keyring that
    /// opens a moment after login and a file that was being written when
    /// it was read are not news.
    const fn settles_in(self) -> i64 {
        match self {
            Self::AccessRevoked
            | Self::Closure
            | Self::Corruption
            | Self::MissedVersions
            | Self::ServerWentBack
            | Self::PendingRemoval => 0,
            Self::Locked | Self::Quota | Self::Error => 30,
            Self::NotEverything => 600,
        }
    }

    /// What stops the backups or takes them away.
    const fn important(self) -> bool {
        matches!(
            self,
            Self::AccessRevoked
                | Self::Closure
                | Self::Corruption
                | Self::Quota
                | Self::Error
                | Self::ServerWentBack
        )
    }

    /// The issue a notice about one tells of.
    const fn issue(self) -> Option<&'static str> {
        match self {
            Self::MissedVersions => Some(issue::MISSED_VERSIONS),
            Self::ServerWentBack => Some(issue::SERVER_WENT_BACK),
            _ => None,
        }
    }
}

/// A subject that comes and goes is told again no sooner than this.
const COOLDOWN: i64 = 6 * 3600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    Show(Notice),
    /// By the notice's ID: what it said is no longer true.
    Withdraw(String),
}

/// Decides when a state is worth a notification (DESIGN.md, "Activity and
/// notifications"): on the change, once, and not again while it lasts.
#[derive(Debug, Default)]
pub struct Watch {
    true_since: HashMap<Subject, i64>,
    told_at: HashMap<Subject, i64>,
    standing: HashSet<Subject>,
}

fn subjects(status: &Status) -> Vec<Subject> {
    let mut subjects = Vec::new();
    let of_state = match status.state {
        AgentState::Locked => Some(Subject::Locked),
        AgentState::AccessRevoked => Some(Subject::AccessRevoked),
        AgentState::ClosurePending => Some(Subject::Closure),
        AgentState::CorruptionDetected => Some(Subject::Corruption),
        AgentState::QuotaBlocked => Some(Subject::Quota),
        AgentState::Error => Some(Subject::Error),
        _ => None,
    };
    subjects.extend(of_state);
    let incomplete = status.roots.iter().any(|root| root.unavailable.is_some())
        || status.issues.iter().any(facts::is_problem);
    // Under a state of its own the headline is that state's, and so is
    // the notification.
    if incomplete && of_state.is_none() && status.state != AgentState::InitialSetup {
        subjects.push(Subject::NotEverything);
    }
    for told in [Subject::MissedVersions, Subject::ServerWentBack] {
        if status
            .issues
            .iter()
            .any(|issue| Some(issue.kind.as_str()) == told.issue())
        {
            subjects.push(told);
        }
    }
    // The versions go with the account: the closure's notice says it.
    if status.pending_versions > 0 && status.state != AgentState::ClosurePending {
        subjects.push(Subject::PendingRemoval);
    }
    subjects
}

fn notice(lang: Lang, clock: &Clock, status: &Status, subject: Subject) -> Notice {
    let headline = facts::headline(lang, clock, status);
    let first_line = |headline: &facts::Headline| headline.lines.first().cloned();
    let (title, body) = match subject {
        Subject::MissedVersions | Subject::ServerWentBack => {
            let kind = subject.issue().expect("a subject that tells of an issue");
            (
                text::issue_title(lang, kind).to_owned(),
                status
                    .issues
                    .iter()
                    .find(|issue| issue.kind == kind)
                    .map(|issue| issue.detail.clone()),
            )
        }
        // Routine retention and a removal somebody asked for look the
        // same from here: one notice for all of them, with the time.
        Subject::PendingRemoval => (
            text::versions_pending(lang, status.pending_versions),
            Some(status.next_removal_at.map_or_else(
                || text::pending_explained(lang).to_owned(),
                |at| text::first_not_before(lang, clock, at),
            )),
        ),
        // The headline may be another state's, a pause's for one.
        Subject::NotEverything => {
            let away = status
                .roots
                .iter()
                .filter(|root| root.unavailable.is_some())
                .count() as u64;
            let problems = status
                .issues
                .iter()
                .filter(|issue| facts::is_problem(issue));
            (
                text::not_everything(lang).to_owned(),
                Some(if away > 0 {
                    text::folders_unavailable(lang, away)
                } else {
                    text::problems_count(lang, problems.count() as u64)
                }),
            )
        }
        _ => (headline.title.clone(), first_line(&headline)),
    };
    Notice {
        id: subject.id().to_owned(),
        title,
        body: body.unwrap_or_default(),
        important: subject.important(),
    }
}

impl Watch {
    pub fn observe(&mut self, lang: Lang, clock: &Clock, status: &Status) -> Vec<Word> {
        let now = clock.now;
        let current = subjects(status);
        let mut words = Vec::new();
        self.true_since
            .retain(|subject, _| current.contains(subject));
        let gone: Vec<Subject> = self
            .standing
            .iter()
            .copied()
            .filter(|subject| !current.contains(subject))
            .collect();
        for subject in gone {
            self.standing.remove(&subject);
            words.push(Word::Withdraw(subject.id().to_owned()));
        }
        for subject in current {
            let since = *self.true_since.entry(subject).or_insert(now);
            let settled = now - since >= subject.settles_in();
            let cooled = self
                .told_at
                .get(&subject)
                .is_none_or(|told| now - told >= COOLDOWN);
            if settled && cooled && self.standing.insert(subject) {
                self.told_at.insert(subject, now);
                words.push(Word::Show(notice(lang, clock, status, subject)));
            }
        }
        words
    }

    /// A notice that did not reach the desktop was not told: the next
    /// look offers it again.
    pub fn untold(&mut self, id: &str) {
        self.standing.retain(|subject| subject.id() != id);
        self.told_at.retain(|subject, _| subject.id() != id);
    }
}

const EVERY: Duration = Duration::from_secs(1);
/// The language is a setting of the window's, kept in a file: looked at
/// this often.
const SETTINGS_EVERY: u32 = 5;
/// After a notice that was not delivered (a portal that is not up yet at
/// login, a desktop without one), the next try waits this long.
const NOTICE_RETRY: u32 = 30;

/// The thread that keeps the tray item and the notifications in step
/// with the agent. Without a session bus it does nothing, and says so
/// once.
pub struct Presence {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Presence {
    pub fn start(backend: Arc<Backend>, signals: Arc<Signals>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("bakkit-presence".to_owned())
            .spawn({
                let stop = Arc::clone(&stop);
                move || {
                    // The bus connection is a socket of this runtime.
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime.block_on(keep(&backend, &signals, &stop)),
                        Err(error) => eprintln!("bakkit: no tray and no notifications: {error}"),
                    }
                }
            })
            .map_err(|error| eprintln!("bakkit: no tray and no notifications: {error}"))
            .ok();
        Self { stop, thread }
    }

    /// Takes the tray item away and ends the thread.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn carry_out(backend: &Arc<Backend>, signals: &Arc<Signals>, command: Command) {
    let request = match command {
        Command::Open => return signals.ask(None),
        Command::Review(action) => return signals.ask(Some(action)),
        Command::BackUpNow => Request::Rescan,
        Command::Pause => Request::Pause,
        Command::Resume => Request::Resume,
        Command::Quit => Request::Quit,
    };
    // The agent answers between two files, which may take a while, and
    // this is called on the thread that serves the tray.
    let backend = Arc::clone(backend);
    std::thread::spawn(move || {
        if let Err(error) = backend.request(request) {
            eprintln!("bakkit: {error}");
        }
    });
}

async fn keep(backend: &Arc<Backend>, signals: &Arc<Signals>, stop: &AtomicBool) {
    let icons = backend.directory().path().join("tray");
    let system_lang = Lang::of_session();
    let mut lang = system_lang;
    let mut tray: Option<Tray<Command>> = None;
    let mut tray_tried = false;
    let mut notifier: Option<Notifier> = None;
    let mut notices_due = 0;
    let mut undelivered = false;
    let mut watch = Watch::default();
    let mut round: u32 = 0;
    while !stop.load(Ordering::Relaxed) {
        if round.is_multiple_of(SETTINGS_EVERY) {
            lang = effects::load_settings(backend.directory())
                .lang
                .resolve(system_lang);
        }
        // None while a device is being set up: what is shown stays.
        if let Some(status) = backend.status() {
            let clock = Clock::system();
            let look = tray_look(lang, &clock, &status);
            match &mut tray {
                Some(shown) => {
                    shown.show(look).await;
                }
                None if !tray_tried => {
                    tray_tried = true;
                    let on_command = {
                        let backend = Arc::clone(backend);
                        let signals = Arc::clone(signals);
                        move |command| carry_out(&backend, &signals, command)
                    };
                    match Tray::start(&icons, look, on_command).await {
                        Ok(started) => tray = Some(started),
                        Err(error) => eprintln!("bakkit: no tray icon: {error}"),
                    }
                }
                None => {}
            }
            let words = if round >= notices_due {
                watch.observe(lang, &clock, &status)
            } else {
                Vec::new()
            };
            for word in words {
                if notifier.is_none() {
                    notifier = Notifier::connect().await.ok();
                }
                let sent = match (&notifier, &word) {
                    (Some(notifier), Word::Show(notice)) => notifier.show(notice).await,
                    (Some(notifier), Word::Withdraw(id)) => notifier.withdraw(id).await,
                    (None, _) => Err("no notification service answers".to_owned()),
                };
                match sent {
                    Ok(()) => undelivered = false,
                    Err(error) => {
                        // Said once, not at every try.
                        if !undelivered {
                            eprintln!("bakkit: a notification was not delivered: {error}");
                        }
                        undelivered = true;
                        if let Word::Show(notice) = &word {
                            watch.untold(&notice.id);
                        }
                        notices_due = round.wrapping_add(NOTICE_RETRY);
                    }
                }
            }
        }
        round = round.wrapping_add(1);
        tokio::time::sleep(EVERY).await;
    }
    if let Some(tray) = tray {
        tray.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bakkit_agent::agent::{Issue, RootStatus};

    const NOW: i64 = 1_796_300_000;

    fn at(seconds: i64) -> Clock {
        Clock::fixed(NOW + seconds, 3600)
    }

    fn idle() -> Status {
        Status {
            state: AgentState::IdleProtected,
            detail: None,
            server_url: Some("https://backup.example.org/bakkit".to_owned()),
            alias: Some("desk".to_owned()),
            roots: vec![RootStatus {
                id: String::new(),
                path: "/home/u/Documents".to_owned(),
                files: 12,
                waiting_for_rescan: false,
                unavailable: None,
            }],
            queued_paths: 0,
            spooled_versions: 0,
            spool_bytes: 0,
            spool_budget: 1 << 30,
            last_commit_seq: Some(41),
            last_commit_at: Some(NOW - 1000),
            pending_versions: 0,
            next_removal_at: None,
            issues: Vec::new(),
            keys_open: true,
            working_on: None,
        }
    }

    fn in_state(state: AgentState) -> Status {
        Status { state, ..idle() }
    }

    fn with_issue(kind: &str) -> Status {
        let mut status = idle();
        status.issues.push(Issue {
            kind: kind.to_owned(),
            subject: "/home/u/Documents/a.txt".to_owned(),
            detail: "what the agent said".to_owned(),
            first_seen: NOW - 100,
            last_seen: NOW,
            count: 1,
        });
        status
    }

    fn commands(look: &TrayLook<Command>) -> Vec<Command> {
        look.entries
            .iter()
            .filter_map(|entry| match entry {
                TrayEntry::Command { command, .. } => Some(*command),
                TrayEntry::Separator => None,
            })
            .collect()
    }

    fn shown(words: &[Word]) -> Vec<&str> {
        words
            .iter()
            .filter_map(|word| match word {
                Word::Show(notice) => Some(notice.id.as_str()),
                Word::Withdraw(_) => None,
            })
            .collect()
    }

    /// DESIGN.md, "Tray and background behavior": an icon and a badge per
    /// kind of state, and the status in words as the menu's first line.
    #[test]
    fn the_tray_says_what_the_headline_says() {
        let cases = [
            (idle(), TrayIcon::Protected),
            (in_state(AgentState::Scanning), TrayIcon::Working),
            (in_state(AgentState::Uploading), TrayIcon::Working),
            (in_state(AgentState::Paused), TrayIcon::Paused),
            (in_state(AgentState::Offline), TrayIcon::Offline),
            (in_state(AgentState::Locked), TrayIcon::Attention),
            (with_issue(issue::FILE_UNREADABLE), TrayIcon::Attention),
            (in_state(AgentState::QuotaBlocked), TrayIcon::Problem),
            (in_state(AgentState::AccessRevoked), TrayIcon::Problem),
            (in_state(AgentState::ClosurePending), TrayIcon::Problem),
            (in_state(AgentState::CorruptionDetected), TrayIcon::Problem),
            (in_state(AgentState::Error), TrayIcon::Problem),
            (in_state(AgentState::InitialSetup), TrayIcon::Setup),
        ];
        for (status, icon) in cases {
            for lang in [Lang::En, Lang::Cs] {
                let look = tray_look(lang, &at(0), &status);
                assert_eq!(look.icon, icon, "{:?}", status.state);
                assert_eq!(
                    look.status,
                    facts::headline(lang, &at(0), &status).title,
                    "{:?}",
                    status.state
                );
                assert_eq!(look.on_click, Command::Open);
                let commands = commands(&look);
                assert_eq!(commands.first(), Some(&Command::Open));
                assert_eq!(commands.last(), Some(&Command::Quit));
            }
        }
    }

    #[test]
    fn the_menu_offers_what_the_state_allows() {
        let look = tray_look(Lang::En, &at(0), &idle());
        assert_eq!(
            commands(&look),
            [
                Command::Open,
                Command::BackUpNow,
                Command::Pause,
                Command::Quit
            ]
        );
        let look = tray_look(Lang::En, &at(0), &in_state(AgentState::Paused));
        assert_eq!(
            commands(&look),
            [Command::Open, Command::Resume, Command::Quit]
        );
        let mut pending = idle();
        pending.pending_versions = 3;
        assert!(
            commands(&tray_look(Lang::En, &at(0), &pending))
                .contains(&Command::Review(Action::ReviewPending))
        );
        assert_eq!(
            commands(&tray_look(
                Lang::En,
                &at(0),
                &in_state(AgentState::InitialSetup)
            )),
            [Command::Open, Command::Review(Action::SetUp), Command::Quit]
        );
        assert_eq!(
            commands(&tray_look(
                Lang::En,
                &at(0),
                &in_state(AgentState::AccessRevoked)
            )),
            [
                Command::Open,
                Command::Review(Action::RecoverAccess),
                Command::Quit
            ]
        );
    }

    /// DESIGN.md: "Closure pending replaces misleading backup actions
    /// with review/recovery guidance."
    #[test]
    fn a_pending_closure_leaves_no_backup_action_in_the_menu() {
        let mut closing = in_state(AgentState::ClosurePending);
        closing.pending_versions = 7;
        assert_eq!(
            commands(&tray_look(Lang::En, &at(0), &closing)),
            [
                Command::Open,
                Command::Review(Action::ReviewClosure),
                Command::Quit
            ]
        );
    }

    #[test]
    fn a_healthy_agent_is_not_worth_a_notification() {
        let mut watch = Watch::default();
        for (second, state) in [
            (0, AgentState::Scanning),
            (5, AgentState::Uploading),
            (9, AgentState::IdleProtected),
            (500, AgentState::Offline),
            (900, AgentState::Paused),
            (4000, AgentState::IdleProtected),
        ] {
            let words = watch.observe(Lang::En, &at(second), &in_state(state));
            assert_eq!(words, [], "{state:?}");
        }
    }

    #[test]
    fn a_closure_is_told_at_once_with_high_priority_and_only_once() {
        let mut watch = Watch::default();
        let closing = in_state(AgentState::ClosurePending);
        let words = watch.observe(Lang::En, &at(0), &closing);
        let [Word::Show(notice)] = words.as_slice() else {
            panic!("{words:?}");
        };
        assert_eq!(notice.id, "closure");
        assert_eq!(notice.title, text::closure_pending(Lang::En));
        assert!(notice.important);
        assert!(!notice.body.is_empty());
        for second in 1..100 {
            assert_eq!(watch.observe(Lang::En, &at(second), &closing), []);
        }
        // Cancelled: the notice is taken back.
        assert_eq!(
            watch.observe(Lang::En, &at(100), &idle()),
            [Word::Withdraw("closure".to_owned())]
        );
    }

    #[test]
    fn a_keyring_that_opens_a_moment_after_login_is_not_news() {
        let mut watch = Watch::default();
        let locked = in_state(AgentState::Locked);
        assert_eq!(watch.observe(Lang::En, &at(0), &locked), []);
        assert_eq!(watch.observe(Lang::En, &at(10), &locked), []);
        assert_eq!(watch.observe(Lang::En, &at(11), &idle()), []);

        // One that stays locked is.
        assert_eq!(watch.observe(Lang::En, &at(20), &locked), []);
        assert_eq!(watch.observe(Lang::En, &at(49), &locked), []);
        let words = watch.observe(Lang::En, &at(50), &locked);
        assert_eq!(shown(&words), ["locked"]);
        let Word::Show(notice) = &words[0] else {
            unreachable!()
        };
        assert!(!notice.important);
    }

    #[test]
    fn what_comes_and_goes_is_not_told_every_time() {
        let mut watch = Watch::default();
        let blocked = in_state(AgentState::QuotaBlocked);
        watch.observe(Lang::En, &at(0), &blocked);
        assert_eq!(
            shown(&watch.observe(Lang::En, &at(30), &blocked)),
            ["quota"]
        );
        assert_eq!(
            watch.observe(Lang::En, &at(60), &idle()),
            [Word::Withdraw("quota".to_owned())]
        );
        // Back within the cooldown: the tray and the window say it.
        watch.observe(Lang::En, &at(100), &blocked);
        assert_eq!(watch.observe(Lang::En, &at(200), &blocked), []);
        assert_eq!(watch.observe(Lang::En, &at(300), &idle()), []);
        // And after it, told again.
        watch.observe(Lang::En, &at(COOLDOWN + 100), &blocked);
        assert_eq!(
            shown(&watch.observe(Lang::En, &at(COOLDOWN + 130), &blocked)),
            ["quota"]
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_is_told_when_it_stays_so() {
        let mut watch = Watch::default();
        let unreadable = with_issue(issue::FILE_UNREADABLE);
        assert_eq!(watch.observe(Lang::En, &at(0), &unreadable), []);
        assert_eq!(watch.observe(Lang::En, &at(599), &unreadable), []);
        let words = watch.observe(Lang::En, &at(600), &unreadable);
        let [Word::Show(notice)] = words.as_slice() else {
            panic!("{words:?}");
        };
        assert_eq!(notice.title, text::not_everything(Lang::En));
        assert_eq!(notice.body, text::problems_count(Lang::En, 1));

        // What did not reach the desktop is offered again, as it was.
        watch.untold(&notice.id);
        let again = watch.observe(Lang::En, &at(601), &unreadable);
        assert_eq!(again, words);
        assert!(watch.observe(Lang::En, &at(602), &unreadable).is_empty());

        // Under a pause the headline is the pause's; the notice is not.
        let mut watch = Watch::default();
        let mut paused = in_state(AgentState::Paused);
        paused.roots[0].unavailable = Some("not there".to_owned());
        watch.observe(Lang::En, &at(0), &paused);
        let words = watch.observe(Lang::En, &at(600), &paused);
        let [Word::Show(notice)] = words.as_slice() else {
            panic!("{words:?}");
        };
        assert_eq!(notice.title, text::not_everything(Lang::En));
        assert_eq!(notice.body, text::folders_unavailable(Lang::En, 1));
    }

    /// F06: the versions an exhausted spool could not keep are said.
    #[test]
    fn missed_versions_are_told_once_until_the_notice_is_dismissed() {
        let mut watch = Watch::default();
        let missed = with_issue(issue::MISSED_VERSIONS);
        let words = watch.observe(Lang::Cs, &at(0), &missed);
        let [Word::Show(notice)] = words.as_slice() else {
            panic!("{words:?}");
        };
        assert_eq!(
            notice.title,
            text::issue_title(Lang::Cs, issue::MISSED_VERSIONS)
        );
        assert_eq!(notice.body, "what the agent said");
        assert_eq!(watch.observe(Lang::Cs, &at(4000), &missed), []);
        assert_eq!(
            watch.observe(Lang::Cs, &at(4001), &idle()),
            [Word::Withdraw("missed-versions".to_owned())]
        );
    }

    /// Threat model, section 5: a server that went back is told at once,
    /// as something that took backups away.
    #[test]
    fn a_server_that_went_back_is_told_at_once() {
        let mut watch = Watch::default();
        let went_back = with_issue(issue::SERVER_WENT_BACK);
        let words = watch.observe(Lang::En, &at(0), &went_back);
        let [Word::Show(notice)] = words.as_slice() else {
            panic!("{words:?}");
        };
        assert_eq!(notice.id, "server-went-back");
        assert_eq!(
            notice.title,
            text::issue_title(Lang::En, issue::SERVER_WENT_BACK)
        );
        assert_eq!(notice.body, "what the agent said");
        assert!(notice.important);
        assert_eq!(
            watch.observe(Lang::En, &at(1), &idle()),
            [Word::Withdraw("server-went-back".to_owned())]
        );
    }

    /// DESIGN.md: retention is aggregated, not told version by version.
    #[test]
    fn versions_waiting_to_be_removed_are_one_notice_however_many_follow() {
        let mut watch = Watch::default();
        let mut pending = idle();
        pending.pending_versions = 1;
        pending.next_removal_at = Some(NOW + 86_400);
        let words = watch.observe(Lang::En, &at(0), &pending);
        let [Word::Show(notice)] = words.as_slice() else {
            panic!("{words:?}");
        };
        assert_eq!(notice.title, text::versions_pending(Lang::En, 1));
        assert_eq!(
            notice.body,
            text::first_not_before(Lang::En, &at(0), NOW + 86_400)
        );
        for (second, count) in [(60, 2), (120, 9), (7200, 40)] {
            pending.pending_versions = count;
            assert_eq!(watch.observe(Lang::En, &at(second), &pending), []);
        }
    }

    #[test]
    fn two_subjects_are_two_notices() {
        let mut watch = Watch::default();
        let mut status = with_issue(issue::MISSED_VERSIONS);
        status.state = AgentState::AccessRevoked;
        status.pending_versions = 2;
        let words = watch.observe(Lang::En, &at(0), &status);
        assert_eq!(
            shown(&words),
            ["access-revoked", "missed-versions", "pending-removal"]
        );
    }
}
