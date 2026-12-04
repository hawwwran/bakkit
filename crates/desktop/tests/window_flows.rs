// SPDX-License-Identifier: AGPL-3.0-or-later
//! The window against a running Bakkit server, from the first screen to
//! Quit, without a terminal (plan M6: "UI flow without CLI"; acceptance
//! F07 as far as one process shows it). Ignored by default because it
//! needs the development stack; `scripts/verify` runs it with
//! `BAKKIT_TEST_SERVER` set.
//!
//! What is driven is what the application runs: the same `Session`, the
//! same `Backend` with its agent on a thread, the same effects, and the
//! same view, drawn without a display and clicked by the words on its
//! buttons. Three things stand in for the desktop: a keyring with a fixed
//! secret, typed text handed over as the message a text field sends, and
//! the event loop, which here is a queue.
//!
//! The pictures of the states it passes through go to `target/screens`
//! (or `BAKKIT_SCREENS_DIR`) as `live-*.png`. None shows recovery words.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bakkit_agent::LoopbackHttp;
use bakkit_agent::agent::{AgentState, NoSecret, SecretSource, StateDir, Timing};
use bakkit_core::{OsRandom, RandomSource};
use bakkit_desktop::app::Signals;
use bakkit_desktop::backend::Backend;
use bakkit_desktop::effects::{load_settings, perform};
use bakkit_desktop::facts::Action;
use bakkit_desktop::model::{
    Dialog, Keeping, Message, Model, Purpose, RestoreTab, Screen, SetupStep, VersionWhat,
};
use bakkit_desktop::text::{self, Clock, Lang};
use bakkit_desktop::update::{Effect, Input, Session};
use bakkit_desktop::view::view;
use iced::Size;
use iced::keyboard::key::Named;
use iced_test::Simulator;
use zeroize::Zeroizing;

const EN: Lang = Lang::En;

struct Keyring;

impl SecretSource for Keyring {
    fn secret(&self) -> Result<Zeroizing<Vec<u8>>, NoSecret> {
        Ok(Zeroizing::new(
            b"what the Secret portal would hand over".to_vec(),
        ))
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let mut suffix = [0u8; 8];
        OsRandom.fill(&mut suffix);
        let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = std::env::temp_dir().join(format!("bakkit-window-{suffix}"));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn screens() -> PathBuf {
    std::env::var_os("BAKKIT_SCREENS_DIR").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screens"),
        PathBuf::from,
    )
}

/// The application without Iced's event loop.
struct Window {
    session: Session,
    backend: Arc<Backend>,
    signals: Arc<Signals>,
    open: bool,
    quit: bool,
}

impl Window {
    fn start(directory: &StateDir) -> Self {
        let signals = Arc::new(Signals::default());
        let backend = Backend::start(
            directory.clone(),
            Arc::new(|| Box::new(Keyring)),
            Timing {
                quiet: 0,
                latest: 0,
                ..Timing::default()
            },
            LoopbackHttp::Allow,
            Arc::new({
                let signals = Arc::clone(&signals);
                move |signal| signals.notify(signal)
            }),
        )
        .expect("the state directory is free");
        let session = Session::new(
            load_settings(directory),
            backend.status().expect("an agent runs"),
            Clock::fixed(now(), 3600),
            EN,
        );
        Self {
            session,
            backend: Arc::new(backend),
            signals,
            open: true,
            quit: false,
        }
    }

    fn model(&self) -> &Model {
        &self.session.model
    }

    /// Feeds one input in and carries out what comes of it, to the end.
    fn send(&mut self, input: Input) {
        let mut effects = VecDeque::from(self.session.update(input));
        while let Some(effect) = effects.pop_front() {
            match effect {
                Effect::CloseWindow => self.open = false,
                Effect::Quit => {
                    self.backend.stop();
                    self.quit = true;
                }
                Effect::ChooseFolder | Effect::ChooseDestination => {
                    panic!("this test types its paths")
                }
                effect => {
                    if let Some(answer) = perform(&self.backend, effect, now()) {
                        effects.extend(self.session.update(answer));
                    }
                }
            }
        }
    }

    fn say(&mut self, message: Message) {
        self.send(Input::View(message));
    }

    fn tick(&mut self) {
        let status = self.backend.status();
        self.send(Input::Tick { now: now(), status });
    }

    /// The view at a height at which nothing has to be scrolled to.
    fn ui(&self) -> Simulator<'_, Message> {
        Simulator::with_size(
            iced::Settings::default(),
            Size::new(1100.0, 4000.0),
            view(self.model()),
        )
    }

    fn shows(&self, words: &str) -> bool {
        self.ui().find(words).is_ok()
    }

    #[track_caller]
    fn expect(&self, words: &str) {
        assert!(self.shows(words), "{words:?} is not on the screen");
    }

    /// Clicks the first thing on the screen that carries `words`.
    #[track_caller]
    fn click(&mut self, words: &str) {
        let messages: Vec<Message> = {
            let mut ui = self.ui();
            ui.click(words)
                .unwrap_or_else(|_| panic!("nothing on the screen says {words:?}"));
            ui.into_messages().collect()
        };
        assert!(!messages.is_empty(), "clicking {words:?} did nothing");
        for message in messages {
            self.say(message);
        }
    }

    /// Tab into the dialog's field and Enter, as somebody without a
    /// mouse confirms it.
    #[track_caller]
    fn confirm_with_the_keyboard(&mut self) {
        let messages: Vec<Message> = {
            let mut ui = self.ui();
            let _ = ui.tap_key(Named::Tab);
            let _ = ui.tap_key(Named::Enter);
            ui.into_messages().collect()
        };
        assert_eq!(messages, [Message::DialogConfirm]);
        self.say(Message::DialogConfirm);
    }

    #[track_caller]
    fn wait(&mut self, what: &str, done: impl Fn(&Model) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            self.tick();
            if done(self.model()) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what} did not happen; the agent is {:?} ({:?}), issues {:?}",
                self.model().status.state,
                self.model().status.detail,
                self.model().status.issues,
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn shot(&self, name: &str) {
        let directory = screens();
        fs::create_dir_all(&directory).unwrap();
        let stem = format!("live-{name}");
        for entry in fs::read_dir(&directory).unwrap().flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("{stem}-"))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
        let mut ui = Simulator::with_size(
            iced::Settings::default(),
            Size::new(1100.0, 740.0),
            view(self.model()),
        );
        let snapshot = ui
            .snapshot(&self.model().tokens.theme())
            .expect("a headless renderer draws");
        // `matches_image` writes the picture when there is none.
        assert!(
            snapshot
                .matches_image(directory.join(format!("{stem}.png")))
                .unwrap()
        );
    }

    /// The words go into the dialog that is open, and it is confirmed.
    #[track_caller]
    fn answer_with(&mut self, words: &str) {
        assert!(matches!(self.model().dialog, Some(Dialog::Words { .. })));
        self.say(Message::DialogInput(words.to_owned()));
        self.confirm_with_the_keyboard();
        assert_eq!(self.model().dialog, None, "the server refused");
    }

    fn file(&self, path: &str) -> usize {
        self.model()
            .restore
            .backups
            .as_ref()
            .expect("the backups were read")
            .files
            .iter()
            .position(|file| file.path == path)
            .unwrap_or_else(|| panic!("{path} is not in the backups"))
    }

    fn keeping(&self, path: &str) -> Vec<Keeping> {
        let file = self.file(path);
        self.model().restore.backups.as_ref().unwrap().files[file]
            .versions
            .iter()
            .map(|version| version.keeping)
            .collect()
    }
}

fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[test]
#[ignore = "needs the development stack (BAKKIT_TEST_SERVER)"]
fn a_backup_is_set_up_restored_managed_and_closed_from_the_window() {
    let server = std::env::var("BAKKIT_TEST_SERVER").expect("BAKKIT_TEST_SERVER names the stack");
    let scratch = Scratch::new();
    let directory = StateDir::at(scratch.0.join("state"), scratch.0.join("run"));
    let documents = scratch.0.join("Documents");
    write(&documents.join("letter.txt"), b"first draft");
    write(&documents.join("taxes/2026.ods"), &[7; 300_000]);

    // First start: nothing is set up, and the window says so.
    let mut window = Window::start(&directory);
    window.expect(text::not_set_up(EN));
    window.shot("01-not-set-up");
    window.click(text::action(EN, Action::SetUp));
    window.say(Message::SetupServer(server.clone()));
    window.say(Message::SetupAlias("window-flow".to_owned()));
    window.click(text::continue_(EN));

    // The account is free: 24 words, to be written down and given back.
    let Some(SetupStep::ShowWords { words, .. }) = window
        .model()
        .setup
        .as_ref()
        .map(|setup| setup.step.clone())
    else {
        panic!(
            "no words: {:?}",
            window
                .model()
                .setup
                .as_ref()
                .and_then(|setup| setup.error.clone())
        );
    };
    assert_eq!(words.len(), 24);
    window.expect(text::words_title(EN));
    window.click(text::words_written(EN));
    window.click(text::continue_(EN));
    let Some(SetupStep::ConfirmWords { positions, .. }) = window
        .model()
        .setup
        .as_ref()
        .map(|setup| setup.step.clone())
    else {
        panic!("the words were not asked back");
    };
    for (slot, position) in positions.into_iter().enumerate() {
        window.say(Message::SetupAnswer(slot, words[position].clone()));
    }
    window.click(text::create_storage(EN));
    assert_eq!(window.model().setup, None, "the claim failed");
    assert_eq!(window.model().screen, Screen::Folders);
    let words = words.join(" ");

    // A folder, and the truth about it: not "backed up" before it is.
    window.tick();
    window.say(Message::Go(Screen::Overview));
    window.expect(text::no_folder(EN));
    assert!(!window.shows(text::protected(EN)));
    window.click(text::action(EN, Action::AddFolder));
    assert_eq!(window.model().screen, Screen::Folders);
    window.say(Message::FolderInput(
        documents.to_string_lossy().into_owned(),
    ));
    window.click(text::add(EN));
    assert_eq!(window.model().notice, None);
    window.wait("the first backup", |model| {
        model.status.state == AgentState::IdleProtected
            && model.status.roots.iter().any(|root| root.files == 2)
            && model.lifecycle.is_some()
    });
    window.say(Message::Go(Screen::Overview));
    window.expect(text::protected(EN));
    window.shot("02-protected");

    // A second version of the letter.
    write(&documents.join("letter.txt"), b"second draft, longer");
    window.say(Message::Act(Action::BackUpNow));
    let seq = window.model().status.last_commit_seq;
    window.wait("the second version", |model| {
        model.status.last_commit_seq > seq && model.status.state == AgentState::IdleProtected
    });

    // Restore: the newest letter, then the older version of it.
    window.say(Message::Go(Screen::Restore));
    window.expect("letter.txt");
    let letter = window.file("letter.txt");
    window.say(Message::RestoreSelect(letter, true));
    let restored = scratch.0.join("restored");
    window.say(Message::RestoreDestination(
        restored.to_string_lossy().into_owned(),
    ));
    window.click(&text::restore_selected(EN, 1));
    assert_eq!(
        fs::read(restored.join("Documents/letter.txt")).unwrap(),
        b"second draft, longer"
    );
    window.expect(&text::restored(EN, 1, &restored.to_string_lossy()));

    window.say(Message::RestoreOpenFile(Some(letter)));
    window.expect(text::restore_this(EN));
    window.shot("03-restore-versions");
    let older = scratch.0.join("older");
    window.say(Message::RestoreDestination(
        older.to_string_lossy().into_owned(),
    ));
    window.say(Message::RestoreVersion {
        file: letter,
        version: 1,
    });
    assert_eq!(
        fs::read(older.join("Documents/letter.txt")).unwrap(),
        b"first draft"
    );
    // What is there is never replaced: the same restore again reports it.
    window.say(Message::RestoreVersion {
        file: letter,
        version: 0,
    });
    assert_eq!(
        fs::read(older.join("Documents/letter.txt")).unwrap(),
        b"first draft"
    );
    window.expect(&text::not_restored(EN, 1));

    // The older version is removed, which the words are asked for, and
    // nothing is gone: it waits, it can be recalled, and it is.
    let old_version = window.model().restore.backups.as_ref().unwrap().files[letter].versions[1]
        .version_id
        .clone();
    let named =
        |make: fn(String, String) -> Purpose| make(old_version.clone(), "letter.txt".to_owned());
    window.expect(text::remove_version_button(EN));
    window.say(Message::AskWords(named(|version_id, path| {
        Purpose::RemoveVersion { version_id, path }
    })));
    window.expect(text::remove_version_title(EN));
    // Wrong words change nothing and say so.
    window.say(Message::DialogInput("abandon ".repeat(24)));
    window.confirm_with_the_keyboard();
    assert!(matches!(
        window.model().dialog,
        Some(Dialog::Words {
            busy: false,
            error: Some(_),
            ..
        })
    ));
    window.answer_with(&words);
    assert!(matches!(
        window.keeping("letter.txt")[..],
        [
            Keeping::Kept,
            Keeping::Pending {
                not_before: Some(_),
                ..
            }
        ]
    ));
    // The agent is told to look, so the tray and the notification do not
    // lag a quarter of an hour behind the window.
    window.wait("the agent to see the version that waits", |model| {
        model.status.pending_versions == 1
    });
    window.say(Message::RestoreTab(RestoreTab::Pending));
    window.expect(text::pending_rule(EN));
    window.expect(text::recall_button(EN));
    window.shot("04-pending-deletion");

    window.say(Message::AskWords(named(|version_id, path| {
        Purpose::Recall { version_id, path }
    })));
    window.answer_with(&words);
    assert_eq!(window.keeping("letter.txt"), [Keeping::Kept, Keeping::Held]);
    window.say(Message::AskWords(named(|version_id, path| {
        Purpose::ReleaseHold { version_id, path }
    })));
    window.answer_with(&words);
    // Two versions are well within what the retention keeps: released,
    // the version is normal history again.
    assert_eq!(window.keeping("letter.txt"), [Keeping::Kept, Keeping::Kept]);

    // Closing the window: said once, and the backup goes on without it.
    window.send(Input::CloseRequested);
    assert_eq!(window.model().dialog, Some(Dialog::FirstClose));
    window.shot("05-first-close");
    window.click(text::keep_running(EN));
    assert!(!window.open && !window.quit);
    write(&documents.join("made while closed.txt"), b"still backed up");
    window.wait("a backup with the window closed", |model| {
        model.status.state == AgentState::IdleProtected
            && model.status.roots.iter().any(|root| root.files == 3)
    });
    window.open = true;
    window.send(Input::CloseRequested);
    assert!(!window.open, "the second close asks nothing");
    window.open = true;

    // A deleted file stays restorable.
    fs::remove_file(documents.join("taxes/2026.ods")).unwrap();
    window.say(Message::Act(Action::BackUpNow));
    window.wait("the deletion", |model| {
        model.status.state == AgentState::IdleProtected
            && model.status.roots.iter().any(|root| root.files == 2)
    });
    window.say(Message::Go(Screen::Restore));
    window.say(Message::RestoreTab(RestoreTab::Files));
    window.say(Message::Refresh);
    let taxes = window.file("taxes/2026.ods");
    assert_eq!(
        window.model().restore.backups.as_ref().unwrap().files[taxes].versions[0].what,
        VersionWhat::Deleted
    );
    window.say(Message::RestoreFolder("taxes".to_owned()));
    assert!(
        !window.shows("2026.ods"),
        "a deleted file is listed only when asked for"
    );
    window.click(text::show_deleted(EN));
    window.expect("2026.ods");
    window.say(Message::RestoreSelect(letter, false));
    window.say(Message::RestoreSelect(taxes, true));
    let deleted = scratch.0.join("deleted");
    window.say(Message::RestoreDestination(
        deleted.to_string_lossy().into_owned(),
    ));
    window.click(&text::restore_selected(EN, 1));
    assert_eq!(
        fs::read(deleted.join("Documents/taxes/2026.ods")).unwrap(),
        vec![7; 300_000]
    );

    // Closing the account: named, with its consequences, and with the
    // words. Backups stop; what is there stays readable with the words.
    window.say(Message::Go(Screen::Settings));
    window.click(text::close_account_button(EN));
    window.expect(&text::close_identity(EN, "window-flow", &server));
    window.answer_with(&words);
    window.wait("the closure to reach the agent", |model| {
        model.status.state == AgentState::ClosurePending
    });
    // What was done is still said: telling the agent does not wipe it.
    window.expect(text::done(EN, &Purpose::CloseAccount));
    window.say(Message::Go(Screen::Overview));
    window.expect(text::closure_pending(EN));
    assert!(!window.shows(text::protected(EN)));
    window.shot("06-closure-pending");

    window.say(Message::Go(Screen::Restore));
    window.say(Message::Refresh);
    assert!(window.model().restore.needs_words);
    window.click(text::unlock_button(EN));
    window.answer_with(&words);
    assert!(!window.model().restore.needs_words);
    window.say(Message::RestoreFolder(String::new()));
    window.expect("letter.txt");

    // The closure is cancelled. No device has access after that, and
    // the window says how to get it back.
    window.say(Message::Go(Screen::Settings));
    window.click(text::cancel_closure(EN));
    window.answer_with(&words);
    window.wait("the cancelled closure to reach the agent", |model| {
        model.status.state == AgentState::AccessRevoked
    });
    window.say(Message::Go(Screen::Overview));
    window.expect(text::access_revoked(EN));
    window.shot("07-access-revoked");
    window.click(text::action(EN, Action::RecoverAccess));
    window.say(Message::SetupWords(words.clone()));
    window.click(text::connect_button(EN));
    assert_eq!(
        window.model().setup,
        None,
        "the device was not connected again"
    );
    write(&documents.join("after.txt"), b"backed up again");
    window.say(Message::Act(Action::BackUpNow));
    window.wait("a backup after access came back", |model| {
        model.status.state == AgentState::IdleProtected
            && model.status.roots.iter().any(|root| root.files == 3)
    });

    // Quit ends the agent, and the next start goes on where it was.
    window.say(Message::Go(Screen::Settings));
    window.click(text::quit(EN));
    assert_eq!(window.model().dialog, Some(Dialog::Quit));
    window.say(Message::DialogConfirm);
    assert!(window.quit);
    assert!(window.backend.status().is_none());
    let seq = window.model().status.last_commit_seq;
    drop(window);

    let mut window = Window::start(&directory);
    assert!(window.session.settings.close_explained);
    window.wait("the agent after a restart", |model| {
        model.status.state == AgentState::IdleProtected && model.lifecycle.is_some()
    });
    assert_eq!(window.model().status.last_commit_seq, seq);
    assert_eq!(window.model().status.roots.len(), 1);
    window.expect(text::protected(EN));
    // The signals are what a second start would use; none came.
    assert!(!window.signals.take_activate());
    window.say(Message::AskQuit);
    window.say(Message::DialogConfirm);
}
