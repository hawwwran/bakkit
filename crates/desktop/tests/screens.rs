// SPDX-License-Identifier: AGPL-3.0-or-later
//! Every state of the window, drawn without a display (plan M6: "screenshots
//! of states, dark/light, 200% scale"). Each state is a model built by
//! hand; the same code draws it that draws the real window.
//!
//! The pictures go to `target/screens`, or to `BAKKIT_SCREENS_DIR`. They
//! are evidence to look at, not something a later run is compared with:
//! what is asserted is that the words a state must show are there and
//! that its main action lies inside the window at every size, including
//! the 550x370 that a 1100 pixel window is at 200 percent.

use std::path::PathBuf;

use bakkit_agent::agent::{AgentState, Issue, RootStatus, Status, WorkingOn, issue};
use bakkit_desktop::facts::Action;
use bakkit_desktop::model::{
    BackedUpFile, Backups, Dialog, Keeping, Message, Model, Purpose, RestoreState, RestoreTab,
    Screen, Setup, SetupStep, Version, VersionWhat,
};
use bakkit_desktop::text::{self, Clock, Lang};
use bakkit_desktop::theme::{DARK, LIGHT, Tone};
use bakkit_desktop::view::view;
use bakkit_protocol::{
    AccountState, ClosureStatus, Footprint, LifecyclePolicy, LifecycleStatus, RemovalReason,
    RetentionSettings, VersionCounts,
};
use iced::Size;
use iced::keyboard::key::Named;
use iced_test::Simulator;

const NOW: i64 = 1_796_300_000;
const DAY: i64 = 86_400;

const SIZES: [(&str, f32, f32); 3] = [
    ("1100x740", 1100.0, 740.0),
    ("820x600", 820.0, 600.0),
    // A 1100x740 window at 200 percent.
    ("200pct", 550.0, 370.0),
];

fn root(path: &str, files: u64) -> RootStatus {
    RootStatus {
        id: String::new(),
        path: path.to_owned(),
        files,
        waiting_for_rescan: false,
        unavailable: None,
    }
}

fn status() -> Status {
    Status {
        state: AgentState::IdleProtected,
        detail: None,
        server_url: Some("https://backup.example.org/bakkit".to_owned()),
        alias: Some("desk".to_owned()),
        roots: vec![
            root("/home/ada/Documents", 1284),
            root("/home/ada/Pictures", 9310),
        ],
        queued_paths: 0,
        spooled_versions: 0,
        spool_bytes: 0,
        spool_budget: 1 << 30,
        last_commit_seq: Some(412),
        last_commit_at: Some(NOW - 420),
        pending_versions: 0,
        next_removal_at: None,
        issues: Vec::new(),
        keys_open: true,
        working_on: None,
    }
}

fn an_issue(kind: &str, subject: &str, detail: &str) -> Issue {
    Issue {
        kind: kind.to_owned(),
        subject: subject.to_owned(),
        detail: detail.to_owned(),
        first_seen: NOW - 3 * DAY,
        last_seen: NOW - 900,
        count: 4,
    }
}

fn lifecycle() -> LifecycleStatus {
    LifecycleStatus {
        account_state: AccountState::Active,
        generation: 7,
        server_time: NOW,
        policy: LifecyclePolicy {
            deletion_protection_days: 30,
            retention: RetentionSettings {
                enabled: true,
                versions_per_window: 10,
                window_seconds: 86_400,
                horizon_days: 365,
            },
        },
        closure: None,
        versions: VersionCounts {
            retained: 31_204,
            pending: 0,
            held: 0,
            purging: 0,
            next_eligible_at: None,
        },
        bytes: Footprint {
            retained_bytes: 41_300_000_000,
            held_bytes: 0,
            pending_bytes: 0,
            other_bytes: 200_000_000,
            stored_bytes: 41_500_000_000,
            reserved_bytes: 0,
            quota_bytes: Some(100_000_000_000),
        },
        removal_suspended: false,
        last_commit_seq: Some(9_310),
        last_event_id: Some(40),
    }
}

fn model() -> Model {
    Model {
        lang: Lang::En,
        tokens: LIGHT,
        clock: Clock::fixed(NOW, 3600),
        width: 1100.0,
        screen: Screen::Overview,
        status: status(),
        lifecycle: Some(lifecycle()),
        lifecycle_error: None,
        events: Vec::new(),
        setup: None,
        folder_input: String::new(),
        restore: RestoreState::default(),
        activity_all: false,
        theme_choice: Default::default(),
        lang_choice: Default::default(),
        start_at_login: Some(true),
        start_at_login_asked: None,
        dialog: None,
        notice: None,
        busy: false,
        version: "0.1.0",
    }
}

fn version(id: u8, days_ago: i64, what: VersionWhat, keeping: Keeping) -> Version {
    Version {
        version_id: format!("{id:032x}"),
        commit_seq: 400 - u64::from(id),
        received_at: Some(NOW - days_ago * DAY - 3000),
        what,
        keeping,
    }
}

fn content(size: u64) -> VersionWhat {
    VersionWhat::Content { size, link: false }
}

fn backups() -> Backups {
    let pending = Keeping::Pending {
        not_before: Some(NOW + 12 * DAY),
        reason: Some(RemovalReason::Retention),
        requested_at: None,
    };
    let file = |root, path: &str, versions| BackedUpFile {
        root,
        path: path.to_owned(),
        versions,
    };
    Backups {
        roots: vec![
            "/home/ada/Documents".to_owned(),
            "/home/ada/Pictures".to_owned(),
        ],
        files: vec![
            file(
                0,
                "taxes/2026/return.ods",
                vec![
                    version(1, 0, content(48_211), Keeping::Kept),
                    version(2, 3, content(47_902), Keeping::Kept),
                    version(3, 40, content(31_000), pending),
                    version(4, 90, content(12_500), Keeping::Held),
                ],
            ),
            file(
                0,
                "letter to the landlord.odt",
                vec![version(5, 2, content(18_400), Keeping::Kept)],
            ),
            file(
                0,
                "notes.txt",
                vec![
                    version(6, 1, VersionWhat::Deleted, Keeping::Kept),
                    version(
                        7,
                        20,
                        content(2_100),
                        Keeping::Pending {
                            not_before: Some(NOW + 2 * DAY),
                            reason: Some(RemovalReason::Requested),
                            requested_at: Some(NOW - 28 * DAY),
                        },
                    ),
                ],
            ),
            // A name as long as a name may be, one with a line break and
            // a direction override in it, and one in another script.
            file(
                0,
                &format!("{}.pdf", "very-long-name-".repeat(13)),
                vec![version(8, 5, content(1_200_000), Keeping::Kept)],
            ),
            file(
                0,
                "invoice\n\u{202E}fdp.exe",
                vec![version(9, 6, content(900), Keeping::Kept)],
            ),
            file(
                0,
                "příloha — 請求書.txt",
                vec![version(10, 7, content(700), Keeping::Kept)],
            ),
            file(
                1,
                "2026/garden.jpg",
                vec![version(11, 9, content(4_800_000), Keeping::Kept)],
            ),
        ],
        read_at: NOW - 60,
    }
}

fn restore(tab: RestoreTab) -> RestoreState {
    RestoreState {
        tab,
        backups: Some(backups()),
        destination: "/home/ada/Restored".to_owned(),
        ..RestoreState::default()
    }
}

fn words() -> Vec<String> {
    // Not a real phrase: the word list's first words, which fail the
    // checksum on purpose.
    "abandon ability able about above absent absorb abstract absurd abuse access accident \
     account accuse achieve acid acoustic acquire across act action actor actress actual"
        .split(' ')
        .map(str::to_owned)
        .collect()
}

struct Case {
    name: &'static str,
    model: Model,
    /// Words that have to be on the screen.
    shows: Vec<String>,
    /// The label of the action that must not be cut off, if the state
    /// has one.
    action: Option<String>,
}

fn case(name: &'static str, model: Model, shows: &[&str], action: Option<&str>) -> Case {
    Case {
        name,
        model,
        shows: shows.iter().map(|&words| words.to_owned()).collect(),
        action: action.map(str::to_owned),
    }
}

fn cases() -> Vec<Case> {
    let en = Lang::En;
    let act = |action| Some(text::action(en, action));
    let mut cases = vec![case(
        "overview-protected",
        model(),
        &[text::protected(en), "41.5 GB of 100 GB used"],
        act(Action::BackUpNow),
    )];

    // Step 6 of setting up: whether Bakkit starts at login, until it is
    // answered.
    let mut first_time = model();
    first_time.start_at_login = None;
    cases.push(case(
        "overview-start-at-login",
        first_time,
        &[
            text::start_at_login_question(en),
            text::start_at_login_detail(en),
            text::not_now(en),
        ],
        Some(text::start_at_login(en)),
    ));

    let mut uploading = model();
    uploading.status.state = AgentState::Uploading;
    uploading.status.queued_paths = 37;
    uploading.status.working_on = Some(WorkingOn {
        path: "/home/ada/Pictures/2026/holiday.mp4".to_owned(),
        size: 2_400_000_000,
        read: 912_000_000,
    });
    cases.push(case(
        "overview-uploading",
        uploading,
        &[text::uploading(en)],
        None,
    ));

    let mut offline = model();
    offline.status.state = AgentState::Offline;
    offline.status.detail = Some("the server did not answer: connection refused".to_owned());
    offline.status.spooled_versions = 12;
    offline.status.spool_bytes = 48_000_000;
    cases.push(case(
        "overview-offline",
        offline,
        &[text::offline(en)],
        act(Action::Retry),
    ));

    let mut quota = model();
    quota.status.state = AgentState::QuotaBlocked;
    quota.status.queued_paths = 3;
    quota.status.issues = vec![an_issue(
        issue::QUOTA,
        "",
        "180 MB more space is needed for this backup",
    )];
    if let Some(lifecycle) = &mut quota.lifecycle {
        lifecycle.bytes.stored_bytes = 99_900_000_000;
        lifecycle.bytes.pending_bytes = 6_000_000_000;
        lifecycle.versions.pending = 420;
        lifecycle.versions.next_eligible_at = Some(NOW + 9 * DAY);
    }
    cases.push(case(
        "overview-quota",
        quota.clone(),
        &[
            text::quota_blocked(en),
            "180 MB more space is needed for this backup",
            text::backups_kept(en),
        ],
        act(Action::ReviewStorage),
    ));
    let mut quota_activity = quota;
    quota_activity.screen = Screen::Activity;
    cases.push(case(
        "activity-quota",
        quota_activity,
        &[text::quota_blocked(en), "Support code: quota"],
        act(Action::ReviewStorage),
    ));

    let mut locked = model();
    locked.status.state = AgentState::Locked;
    locked.status.detail = Some(
        "the keyring is locked; unlock it (logging in to the desktop usually does)".to_owned(),
    );
    cases.push(case(
        "overview-locked",
        locked,
        &[text::locked(en)],
        act(Action::Retry),
    ));

    let mut paused = model();
    paused.status.state = AgentState::Paused;
    paused.status.queued_paths = 5;
    cases.push(case(
        "overview-paused",
        paused,
        &[text::paused(en)],
        act(Action::Resume),
    ));

    let mut closing = model();
    closing.status.state = AgentState::ClosurePending;
    if let Some(lifecycle) = &mut closing.lifecycle {
        lifecycle.account_state = AccountState::ClosurePending;
        lifecycle.closure = Some(ClosureStatus {
            generation: 8,
            scheduled_at: "2026-12-01 09:00:00".to_owned(),
            eligible_at: NOW + 27 * DAY,
        });
    }
    cases.push(case(
        "overview-closure-pending",
        closing.clone(),
        &[text::closure_pending(en)],
        act(Action::ReviewClosure),
    ));
    let mut closing_settings = closing;
    closing_settings.screen = Screen::Settings;
    cases.push(case(
        "settings-closure-pending",
        closing_settings,
        &[text::cancel_closure(en)],
        Some(text::cancel_closure(en)),
    ));

    let mut revoked = model();
    revoked.status.state = AgentState::AccessRevoked;
    revoked.status.detail = Some(
        "the server no longer accepts this device's key; set the device up again with the \
         recovery words"
            .to_owned(),
    );
    cases.push(case(
        "overview-access-revoked",
        revoked,
        &[text::access_revoked(en)],
        act(Action::RecoverAccess),
    ));

    let mut problems = model();
    problems.status.roots.push(RootStatus {
        unavailable: Some("there is no folder at this place any more".to_owned()),
        ..root("/media/ada/Archive", 5210)
    });
    problems.status.issues = vec![
        an_issue(
            issue::ROOT_UNAVAILABLE,
            "/media/ada/Archive",
            "there is no folder at this place any more",
        ),
        an_issue(
            issue::FILE_CHANGING,
            "/home/ada/Documents/mail/Inbox",
            "the version on the server is an older one",
        ),
        an_issue(
            issue::MISSED_VERSIONS,
            "",
            "2 changes to 1 file were not captured while the server could not be reached",
        ),
    ];
    cases.push(case(
        "overview-problems",
        problems.clone(),
        &[text::not_everything(en)],
        act(Action::ReviewProblems),
    ));
    let mut folders = problems.clone();
    folders.screen = Screen::Folders;
    cases.push(case(
        "folders-one-unavailable",
        folders.clone(),
        &[text::folder_unavailable(en)],
        Some(text::choose_folder(en)),
    ));
    let mut remove = folders;
    remove.dialog = Some(Dialog::RemoveFolder {
        path: "/home/ada/Pictures".to_owned(),
    });
    cases.push(case(
        "dialog-remove-folder",
        remove,
        &[
            text::remove_folder_title(en),
            text::remove_folder_detail(en),
        ],
        Some(text::stop_backing_up(en)),
    ));
    let mut activity = problems;
    activity.screen = Screen::Activity;
    activity.activity_all = true;
    cases.push(case(
        "activity-all",
        activity,
        &["Support code: missed-versions"],
        None,
    ));

    let mut pending = model();
    pending.status.pending_versions = 2;
    if let Some(lifecycle) = &mut pending.lifecycle {
        lifecycle.versions.pending = 2;
        lifecycle.versions.next_eligible_at = Some(NOW + 2 * DAY);
        lifecycle.bytes.pending_bytes = 33_100;
        lifecycle.bytes.held_bytes = 12_500;
    }
    pending.screen = Screen::Restore;
    pending.restore = restore(RestoreTab::Files);
    pending.restore.folder = "taxes/2026".to_owned();
    pending.restore.open_file = Some(0);
    pending.restore.selected = vec![0];
    cases.push(case(
        "restore-files",
        pending.clone(),
        &["return.ods"],
        Some("Restore 1 file"),
    ));
    let mut names = pending.clone();
    names.restore.folder = String::new();
    names.restore.open_file = None;
    names.restore.show_deleted = true;
    cases.push(case(
        "restore-long-and-odd-names",
        names,
        &["notes.txt", "příloha — 請求書.txt"],
        None,
    ));
    let mut waiting = pending.clone();
    waiting.restore.tab = RestoreTab::Pending;
    cases.push(case(
        "restore-pending-deletion",
        waiting,
        &[text::pending_rule(en)],
        Some(text::recall_button(en)),
    ));
    let mut recall = pending;
    recall.restore.tab = RestoreTab::Pending;
    recall.dialog = Some(Dialog::Words {
        purpose: Purpose::Recall {
            version_id: format!("{:032x}", 7),
            path: "/home/ada/Documents/notes.txt".to_owned(),
        },
        input: String::new(),
        busy: false,
        error: None,
    });
    cases.push(case(
        "dialog-recall",
        recall,
        &[text::recall_detail(en)],
        Some(text::recall_button(en)),
    ));

    let mut settings = model();
    settings.screen = Screen::Settings;
    let source = text::source_code(en);
    cases.push(case(
        "settings",
        settings.clone(),
        &[
            text::policy_read_only(en),
            "Bakkit 0.1.0",
            &source,
            text::starts_at_login(en),
        ],
        Some(text::stop_starting_at_login(en)),
    ));
    let mut not_at_login = settings.clone();
    not_at_login.start_at_login = Some(false);
    cases.push(case(
        "settings-not-at-login",
        not_at_login,
        &[text::starts_when_opened(en)],
        Some(text::start_at_login(en)),
    ));
    let mut close = settings;
    close.dialog = Some(Dialog::Words {
        purpose: Purpose::CloseAccount,
        input: String::new(),
        busy: false,
        error: None,
    });
    cases.push(case(
        "dialog-close-account",
        close,
        &["Account: desk on https://backup.example.org/bakkit"],
        Some(text::close_account_button(en)),
    ));

    let mut first_close = model();
    first_close.dialog = Some(Dialog::FirstClose);
    cases.push(case(
        "dialog-first-close",
        first_close,
        &[text::first_close_title(en)],
        Some(text::keep_running(en)),
    ));

    let mut not_set_up = model();
    not_set_up.status = Status {
        state: AgentState::InitialSetup,
        server_url: None,
        alias: None,
        roots: Vec::new(),
        last_commit_seq: None,
        last_commit_at: None,
        ..status()
    };
    not_set_up.lifecycle = None;
    cases.push(case(
        "overview-not-set-up",
        not_set_up.clone(),
        &[text::not_set_up(en)],
        act(Action::SetUp),
    ));
    let setup = |step| Setup {
        server_url: "https://backup.example.org/bakkit".to_owned(),
        alias: "desk".to_owned(),
        step,
        busy: false,
        error: None,
    };
    let with_setup = |step| Model {
        setup: Some(setup(step)),
        ..not_set_up.clone()
    };
    cases.push(case(
        "setup-server",
        with_setup(SetupStep::Server),
        &[text::setup_server(en)],
        Some(text::continue_(en)),
    ));
    cases.push(case(
        "setup-show-words",
        with_setup(SetupStep::ShowWords {
            words: words(),
            positions: [2, 11, 20],
            written_down: true,
            copied: true,
        }),
        &[
            text::words_explained(en),
            "abandon",
            "actual",
            text::words_copy(en),
            text::words_copied(en),
        ],
        Some(text::continue_(en)),
    ));
    cases.push(case(
        "setup-confirm-words",
        with_setup(SetupStep::ConfirmWords {
            words: words(),
            positions: [2, 11, 20],
            answers: [String::new(), "accident".to_owned(), String::new()],
        }),
        &["Word 3", "Word 12", "Word 21"],
        Some(text::create_storage(en)),
    ));
    cases.push(case(
        "setup-recover",
        with_setup(SetupStep::EnterWords {
            input: String::new(),
        }),
        &[text::recover_detail(en)],
        Some(text::connect_button(en)),
    ));
    cases.push(case(
        "setup-occupied",
        with_setup(SetupStep::Occupied),
        &[text::occupied_title(en)],
        Some(text::recover_button(en)),
    ));
    let mut refused = with_setup(SetupStep::Server);
    if let Some(setup) = &mut refused.setup {
        setup.error = Some("The server did not answer: connection refused".to_owned());
    }
    cases.push(case(
        "setup-server-error",
        refused,
        &["The server did not answer: connection refused"],
        Some(text::continue_(en)),
    ));

    let mut notice = model();
    notice.notice = Some((
        Tone::Good,
        "Restored 3 files to /home/ada/Restored.".to_owned(),
    ));
    cases.push(case(
        "overview-notice",
        notice,
        &["Restored 3 files to /home/ada/Restored."],
        None,
    ));
    cases
}

fn directory() -> PathBuf {
    std::env::var_os("BAKKIT_SCREENS_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screens"),
        PathBuf::from,
    )
}

/// Draws one state at one size, checks it and saves the picture.
fn draw(case: &Case, variant: &str, mut model: Model, size: (f32, f32), save: bool) {
    model.width = size.0;
    let theme = model.tokens.theme();
    let mut ui = Simulator::with_size(
        iced::Settings::default(),
        Size::new(size.0, size.1),
        view(&model),
    );
    let label = format!("{} ({variant})", case.name);
    // In another language the words differ; that they exist is what
    // `facts` tests.
    if model.lang == Lang::En {
        for words in &case.shows {
            assert!(
                ui.find(words.as_str()).is_ok(),
                "{label}: {words:?} is not on the screen"
            );
        }
        if let Some(action) = &case.action {
            let found = ui
                .find(action.as_str())
                .unwrap_or_else(|_| panic!("{label}: no action {action:?}"));
            let bounds = found.bounds();
            assert!(
                bounds.x >= 0.0 && bounds.x + bounds.width <= size.0 + 0.5,
                "{label}: {action:?} is cut off sideways at {bounds:?}"
            );
            assert!(bounds.width > 0.0 && bounds.height > 0.0, "{label}");
        }
    }
    if save {
        let snapshot = ui.snapshot(&theme).expect("a headless renderer draws");
        let path = directory().join(format!("{}-{variant}.png", case.name));
        // `matches_image` writes the picture when there is none.
        if let Ok(entries) = std::fs::read_dir(directory()) {
            let stem = format!("{}-{variant}-", case.name);
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with(&stem) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        assert!(
            snapshot
                .matches_image(&path)
                .expect("the picture is written")
        );
    }
}

#[test]
fn every_state_is_drawn_with_its_words_and_its_action_inside_the_window() {
    let cases = cases();
    for case in &cases {
        for (size_name, width, height) in SIZES {
            draw(case, size_name, case.model.clone(), (width, height), true);
        }
        let dark = Model {
            tokens: DARK,
            ..case.model.clone()
        };
        draw(case, "dark", dark, (1100.0, 740.0), true);
        let czech = Model {
            lang: Lang::Cs,
            ..case.model.clone()
        };
        // Czech words are longer: the layout has to hold them too.
        draw(case, "cs-820x600", czech, (820.0, 600.0), true);
    }
    assert!(cases.len() >= 25);
}

fn simulator(model: &Model, size: (f32, f32)) -> Simulator<'_, Message> {
    Simulator::with_size(
        iced::Settings::default(),
        Size::new(size.0, size.1),
        view(model),
    )
}

/// Tab with Shift held, which the simulator's own helpers do not send.
fn shift_tab() -> [iced::Event; 1] {
    use iced::keyboard::{Event, Key, Location, Modifiers, key};
    [iced::Event::Keyboard(Event::KeyPressed {
        key: Key::Named(key::Named::Tab),
        modified_key: Key::Named(key::Named::Tab),
        physical_key: key::Physical::Code(key::Code::Tab),
        location: Location::Standard,
        modifiers: Modifiers::SHIFT,
        text: None,
        repeat: false,
    })]
}

fn a_setup(step: SetupStep) -> Model {
    Model {
        setup: Some(Setup {
            server_url: "https://backup.example.org".to_owned(),
            alias: String::new(),
            step,
            busy: false,
            error: None,
        }),
        ..model()
    }
}

#[test]
fn tab_walks_the_fields_and_buttons_in_order_and_enter_presses() {
    let setup = a_setup(SetupStep::Server);
    let mut ui = simulator(&setup, (1100.0, 740.0));
    // The first Tab lands in the first field, and typing goes there.
    let _ = ui.tap_key(Named::Tab);
    let _ = ui.typewrite("x");
    // The second field, then the two buttons.
    let _ = ui.tap_key(Named::Tab);
    let _ = ui.typewrite("y");
    let _ = ui.tap_key(Named::Tab);
    let _ = ui.tap_key(Named::Enter);
    let _ = ui.tap_key(Named::Tab);
    let _ = ui.tap_key(Named::Space);
    // Past the last control the focus starts over, and back again.
    let _ = ui.tap_key(Named::Tab);
    let _ = ui.typewrite("z");
    let _ = ui.simulate(shift_tab());
    let _ = ui.tap_key(Named::Enter);
    let messages: Vec<Message> = ui.into_messages().collect();
    assert_eq!(
        messages,
        [
            Message::SetupServer("https://backup.example.orgx".to_owned()),
            Message::SetupAlias("y".to_owned()),
            Message::SetupContinue,
            Message::SetupCancel,
            // The field goes on from what was typed into it before.
            Message::SetupServer("https://backup.example.orgxz".to_owned()),
            Message::SetupCancel,
        ]
    );
}

#[test]
fn a_disabled_button_is_passed_by() {
    let mut setup = a_setup(SetupStep::Server);
    setup.setup.as_mut().unwrap().server_url.clear();
    let mut ui = simulator(&setup, (1100.0, 740.0));
    // Two fields, then Cancel: Continue has nothing to continue with.
    for _ in 0..3 {
        let _ = ui.tap_key(Named::Tab);
    }
    let _ = ui.tap_key(Named::Enter);
    let messages: Vec<Message> = ui.into_messages().collect();
    assert_eq!(messages, [Message::SetupCancel]);
}

#[test]
fn under_a_dialog_nothing_takes_the_focus_and_escape_leaves_it() {
    let mut asked = model();
    asked.screen = Screen::Settings;
    asked.dialog = Some(Dialog::Quit);
    let mut ui = simulator(&asked, (1100.0, 740.0));
    // However often Tab is pressed, Enter presses one of the dialog's
    // two buttons and nothing of the screen below it.
    for _ in 0..7 {
        let _ = ui.tap_key(Named::Tab);
        let _ = ui.tap_key(Named::Enter);
    }
    let _ = ui.tap_key(Named::Escape);
    let messages: Vec<Message> = ui.into_messages().collect();
    assert_eq!(messages.len(), 8, "{messages:?}");
    assert_eq!(messages[0], Message::DialogConfirm);
    assert_eq!(messages[1], Message::DialogCancel);
    assert!(
        messages
            .iter()
            .all(|message| matches!(message, Message::DialogConfirm | Message::DialogCancel)),
        "{messages:?}"
    );

    // Without a dialog Escape does nothing.
    let plain = model();
    let mut ui = simulator(&plain, (1100.0, 740.0));
    let _ = ui.tap_key(Named::Escape);
    assert_eq!(ui.into_messages().count(), 0);
}

#[test]
fn the_control_that_gets_the_focus_is_scrolled_into_sight() {
    let mut settings = model();
    settings.screen = Screen::Settings;
    settings.width = 820.0;
    let quit = text::quit(Lang::En);
    let mut ui = simulator(&settings, (820.0, 600.0));
    assert_eq!(
        ui.find(quit).expect("Quit is on the page").visible_bounds(),
        None,
        "Quit is below what a small window shows"
    );
    // Backwards from nowhere: the last control of the page.
    let _ = ui.simulate(shift_tab());
    let seen = ui
        .find(quit)
        .expect("Quit is on the page")
        .visible_bounds()
        .expect("the focused button is in sight");
    assert!(seen.y >= 0.0 && seen.y + seen.height <= 600.0, "{seen:?}");
    let _ = ui.tap_key(Named::Enter);
    let messages: Vec<Message> = ui.into_messages().collect();
    assert_eq!(messages, [Message::AskQuit]);
}

/// Iced keeps what a widget remembers by its place in the tree: a page
/// that moved when a dialog opened would lose how far it was scrolled and
/// what had the focus.
#[test]
fn a_dialog_leaves_the_page_where_it_is_in_the_tree() {
    use iced::advanced::widget::Tree;

    fn same(one: &Tree, other: &Tree) -> bool {
        one.tag == other.tag
            && one.children.len() == other.children.len()
            && one
                .children
                .iter()
                .zip(&other.children)
                .all(|(one, other)| same(one, other))
    }
    let mut plain = model();
    plain.screen = Screen::Settings;
    let mut asked = plain.clone();
    asked.dialog = Some(Dialog::Quit);

    let without = Tree::new(view(&plain));
    let with = Tree::new(view(&asked));
    // The wrappers that deal with the focus have no place of their own:
    // the root is the stack of the page and, when there is one, the dialog.
    assert_eq!(without.tag, with.tag);
    assert_eq!((without.children.len(), with.children.len()), (1, 2));
    assert!(same(&without.children[0], &with.children[0]));
    assert!(!without.children[0].children.is_empty());
}

#[test]
fn a_click_takes_the_focus_ring_away_and_still_presses() {
    let plain = model();
    let mut ui = simulator(&plain, (1100.0, 740.0));
    let _ = ui.tap_key(Named::Tab);
    ui.click(text::screen(Lang::En, Screen::Folders))
        .expect("the navigation is there");
    // Enter after the click presses nothing: no control has the focus.
    let _ = ui.tap_key(Named::Enter);
    let messages: Vec<Message> = ui.into_messages().collect();
    assert_eq!(messages, [Message::Go(Screen::Folders)]);
}
