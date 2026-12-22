// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the window does with a click, an answer of the backend or a tick
//! of the clock: the model changes, and a list of things to ask of the
//! backend comes out. Nothing here waits, draws or touches the system,
//! so every flow of the window runs in a test.

use std::path::{Path, PathBuf};

use bakkit_agent::agent::{AgentState, Request, Status};
use bakkit_protocol::{LifecycleEvent, LifecycleStatus};

use crate::backend::{Probe, ReadFailure, Restored, SetupFailure};
use crate::facts::Action;
use crate::model::{
    Backups, Dialog, LangChoice, Message, Model, Purpose, RestoreState, RestoreTab, Screen, Setup,
    SetupStep, ThemeChoice, VersionWhat,
};
use crate::text::{self, Clock, Lang};
use crate::theme::{DARK, LIGHT, Tone};

/// How long the server's side of the picture is taken as it was read.
const FACTS_AGE: i64 = 300;
/// How long after a failed read the server is asked again.
const FACTS_RETRY: i64 = 60;
/// The least time between two reads that commits ask for.
const FACTS_SPACING: i64 = 20;

/// What outlives the process (`window.json` in the state directory).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub lang: LangChoice,
    /// The first close of the window said that Bakkit keeps running.
    pub close_explained: bool,
    /// Whether Bakkit starts at login, as last asked for and granted;
    /// `None` until the user has answered the question.
    pub start_at_login: Option<bool>,
}

pub struct Session {
    pub model: Model,
    pub settings: Settings,
    system_dark: bool,
    system_lang: Lang,
    facts_loading: bool,
    /// The answer on its way was asked for before a change.
    facts_stale: bool,
    backups_stale: bool,
    facts_asked_at: i64,
    facts_due: i64,
    /// The newest commit the server's side was read after.
    facts_seq: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    View(Message),
    Tick {
        now: i64,
        /// `None` while a device is being set up: there is no agent then.
        status: Option<Status>,
    },
    Resized(f32),
    SystemDark(bool),
    /// The window's close button.
    CloseRequested,
    Facts(Result<(LifecycleStatus, Vec<LifecycleEvent>), ReadFailure>),
    Backups(Result<Backups, ReadFailure>),
    Probed(Result<Probe, String>),
    NewWords {
        words: Vec<String>,
        positions: [usize; 3],
    },
    SetUp(Result<(), SetupFailure>),
    /// Whether Bakkit now starts at login.
    StartedAtLogin(Result<bool, String>),
    Requested(Request, Result<Option<String>, String>),
    Restored(Result<Restored, ReadFailure>),
    Owner(Purpose, Result<(), String>),
    /// `Ok(None)`: the chooser was dismissed.
    FolderChosen(Result<Option<PathBuf>, String>),
    DestinationChosen(Result<Option<String>, String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Request(Request),
    /// Have the agent ask the server about the account now. Nobody
    /// waits for the answer and it changes nothing on the screen.
    Nudge,
    LoadFacts,
    LoadBackups,
    Probe {
        url: String,
        alias: String,
    },
    NewWords,
    /// Put the new words on the clipboard, for a while.
    CopyWords(String),
    Claim {
        url: String,
        alias: String,
        words: Vec<String>,
    },
    Enroll {
        url: String,
        alias: String,
        words: String,
    },
    Restore {
        version_ids: Vec<String>,
        destination: String,
    },
    Owner {
        purpose: Purpose,
        words: String,
        protection_days: Option<u32>,
    },
    ChooseFolder,
    ChooseDestination,
    /// Ask for Bakkit to start at login, or not to.
    StartAtLogin(bool),
    SaveSettings(Settings),
    CloseWindow,
    Quit,
}

impl Session {
    pub fn new(settings: Settings, status: Status, clock: Clock, system_lang: Lang) -> Self {
        let mut session = Self {
            model: Model {
                lang: system_lang,
                tokens: LIGHT,
                clock,
                width: 1100.0,
                screen: Screen::Overview,
                status,
                lifecycle: None,
                lifecycle_error: None,
                events: Vec::new(),
                setup: None,
                folder_input: String::new(),
                restore: RestoreState::default(),
                activity_all: false,
                theme_choice: settings.theme,
                lang_choice: settings.lang,
                start_at_login: settings.start_at_login,
                start_at_login_asked: None,
                dialog: None,
                notice: None,
                busy: false,
                // Settings shows it, with "dev" after it in a build that holds Tasket's
                // picker (`cargo dev`, or the dev release on hwnhub-dev): the two installs
                // are told apart there.
                version: if cfg!(feature = "tasket") {
                    concat!(env!("CARGO_PKG_VERSION"), " dev")
                } else {
                    env!("CARGO_PKG_VERSION")
                },
            },
            settings,
            system_dark: false,
            system_lang,
            facts_loading: false,
            facts_stale: false,
            backups_stale: false,
            facts_asked_at: 0,
            facts_due: 0,
            facts_seq: None,
        };
        session.apply_appearance();
        session
    }

    fn apply_appearance(&mut self) {
        let dark = match self.settings.theme {
            ThemeChoice::System => self.system_dark,
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
        };
        self.model.tokens = if dark { DARK } else { LIGHT };
        self.model.lang = self.settings.lang.resolve(self.system_lang);
        self.model.theme_choice = self.settings.theme;
        self.model.lang_choice = self.settings.lang;
    }

    fn set_up(&self) -> bool {
        self.model.status.state != AgentState::InitialSetup
    }

    /// Reading the account opens the device's keys, which asks the
    /// keyring. Before the agent has its answer that would be a second
    /// prompt, and after a refusal one more every time it is tried.
    fn readable(&self) -> bool {
        self.set_up() && self.model.status.keys_open
    }

    /// Reads again after something changed. An answer already on its way
    /// is older than the change: it is thrown away and asked for anew.
    fn reload_facts(&mut self) -> Vec<Effect> {
        if self.facts_loading {
            self.facts_stale = true;
            return Vec::new();
        }
        self.load_facts()
    }

    fn reload_backups(&mut self) -> Vec<Effect> {
        if self.model.restore.loading {
            self.backups_stale = true;
            return Vec::new();
        }
        self.load_backups()
    }

    fn load_facts(&mut self) -> Vec<Effect> {
        if self.facts_loading || !self.readable() {
            return Vec::new();
        }
        self.facts_loading = true;
        self.facts_asked_at = self.model.clock.now;
        self.facts_seq = self.model.status.last_commit_seq;
        vec![Effect::LoadFacts]
    }

    fn load_backups(&mut self) -> Vec<Effect> {
        if self.model.restore.loading || !self.readable() {
            return Vec::new();
        }
        self.model.restore.loading = true;
        self.model.restore.error = None;
        vec![Effect::LoadBackups]
    }

    fn ask(&mut self, request: Request) -> Vec<Effect> {
        self.model.busy = true;
        vec![Effect::Request(request)]
    }

    fn go(&mut self, screen: Screen) -> Vec<Effect> {
        self.model.screen = screen;
        if screen == Screen::Restore
            && self.model.restore.backups.is_none()
            && !self.model.restore.needs_words
        {
            return self.load_backups();
        }
        Vec::new()
    }

    pub fn update(&mut self, input: Input) -> Vec<Effect> {
        match input {
            Input::View(message) => self.view(message),
            Input::Tick { now, status } => {
                self.model.clock.now = now;
                let Some(status) = status else {
                    return Vec::new();
                };
                let opened = status.keys_open && !self.model.status.keys_open;
                self.model.status = status;
                let mut effects = Vec::new();
                // A commit changes what the server holds, and a long backup
                // makes one every few seconds: read after it, not after each.
                let newer = self.model.status.last_commit_seq != self.facts_seq
                    && self.model.lifecycle.is_some()
                    && now >= self.facts_asked_at + FACTS_SPACING;
                if self.readable() && (now >= self.facts_due || newer) {
                    self.facts_due = now + FACTS_RETRY;
                    effects.extend(self.load_facts());
                }
                // The list that was asked for while the keys were shut.
                let restore = &self.model.restore;
                if opened
                    && self.model.screen == Screen::Restore
                    && restore.backups.is_none()
                    && !restore.needs_words
                {
                    effects.extend(self.load_backups());
                }
                effects
            }
            Input::Resized(width) => {
                self.model.width = width;
                Vec::new()
            }
            Input::SystemDark(dark) => {
                self.system_dark = dark;
                self.apply_appearance();
                Vec::new()
            }
            Input::CloseRequested => {
                if self.settings.close_explained {
                    return self.close_window();
                }
                // The answer to what was asked with the words is on its
                // way and has to be seen: the explanation waits for the
                // next close.
                if matches!(self.model.dialog, Some(Dialog::Words { busy: true, .. })) {
                    return Vec::new();
                }
                self.settings.close_explained = true;
                self.model.dialog = Some(Dialog::FirstClose);
                vec![Effect::SaveSettings(self.settings)]
            }
            Input::Facts(outcome) => {
                self.facts_loading = false;
                if std::mem::take(&mut self.facts_stale) {
                    return self.load_facts();
                }
                match outcome {
                    Ok((lifecycle, events)) => {
                        self.model.lifecycle = Some(lifecycle);
                        self.model.events = events;
                        self.model.lifecycle_error = None;
                        self.facts_due = self.model.clock.now + FACTS_AGE;
                    }
                    Err(failure) => {
                        self.model.lifecycle_error = Some(match failure {
                            ReadFailure::NeedsWords => {
                                text::unlock_detail(self.model.lang).to_owned()
                            }
                            ReadFailure::Other(reason) => reason,
                        });
                        self.facts_due = self.model.clock.now + FACTS_RETRY;
                    }
                }
                Vec::new()
            }
            Input::Backups(outcome) => {
                self.model.restore.loading = false;
                if std::mem::take(&mut self.backups_stale) {
                    return self.load_backups();
                }
                let restore = &mut self.model.restore;
                match outcome {
                    Ok(backups) => {
                        keep_places(restore, &backups);
                        restore.backups = Some(backups);
                        restore.error = None;
                        restore.needs_words = false;
                    }
                    Err(ReadFailure::NeedsWords) => restore.needs_words = true,
                    Err(ReadFailure::Other(reason)) => restore.error = Some(reason),
                }
                Vec::new()
            }
            Input::Probed(outcome) => {
                let Some(setup) = &mut self.model.setup else {
                    return Vec::new();
                };
                match outcome {
                    // Still busy: the words are on their way.
                    Ok(Probe::Free) => return vec![Effect::NewWords],
                    Ok(Probe::HasBackups) => {
                        setup.step = SetupStep::EnterWords {
                            input: String::new(),
                        };
                    }
                    Err(reason) => setup.error = Some(sentence(&reason)),
                }
                setup.busy = false;
                Vec::new()
            }
            Input::NewWords { words, positions } => {
                if let Some(setup) = &mut self.model.setup {
                    setup.busy = false;
                    setup.step = SetupStep::ShowWords {
                        words,
                        positions,
                        written_down: false,
                        copied: false,
                    };
                }
                Vec::new()
            }
            Input::SetUp(outcome) => {
                match outcome {
                    Ok(()) => {
                        // The words go with it.
                        self.model.setup = None;
                        self.model.notice =
                            Some((Tone::Good, text::setup_done(self.model.lang).to_owned()));
                        self.model.screen = Screen::Folders;
                        self.model.restore = RestoreState::default();
                        self.model.lifecycle = None;
                        self.facts_due = 0;
                    }
                    Err(failure) => {
                        if let Some(setup) = &mut self.model.setup {
                            setup.busy = false;
                            match failure {
                                SetupFailure::Occupied => setup.step = SetupStep::Occupied,
                                SetupFailure::Other(reason) => {
                                    setup.error = Some(sentence(&reason));
                                }
                            }
                        }
                    }
                }
                Vec::new()
            }
            Input::StartedAtLogin(outcome) => {
                let asked = self.model.start_at_login_asked.take();
                let lang = self.model.lang;
                match outcome {
                    Ok(on) => {
                        // The portal's dialog, or the desktop's settings,
                        // said no.
                        if asked == Some(true) && !on {
                            self.model.notice =
                                Some((Tone::Bad, text::start_at_login_refused(lang).to_owned()));
                        }
                        self.settings.start_at_login = Some(on);
                        self.model.start_at_login = Some(on);
                        return vec![Effect::SaveSettings(self.settings)];
                    }
                    Err(reason) => {
                        self.model.notice = Some((
                            Tone::Bad,
                            format!(
                                "{} {}",
                                text::start_at_login_failed(lang),
                                sentence(&reason)
                            ),
                        ));
                    }
                }
                Vec::new()
            }
            Input::Requested(request, outcome) => {
                self.model.busy = false;
                match outcome {
                    Ok(_) => {
                        if matches!(request, Request::AddRoot { .. }) {
                            self.model.folder_input.clear();
                        }
                        // The notice was about what came before.
                        self.model.notice = None;
                    }
                    Err(reason) => self.model.notice = Some((Tone::Bad, sentence(&reason))),
                }
                Vec::new()
            }
            Input::Restored(outcome) => {
                let lang = self.model.lang;
                let restore = &mut self.model.restore;
                restore.restoring = false;
                restore.report = Some(match outcome {
                    Ok(restored) => {
                        let mut lines = Vec::new();
                        let whole = restored.failures.is_empty()
                            && restored.gone == 0
                            && restored.mismatched.is_empty();
                        if restored.files > 0 || whole {
                            lines.push(text::restored(
                                lang,
                                restored.files,
                                &restored.directory.to_string_lossy(),
                            ));
                        }
                        if !restored.failures.is_empty() {
                            lines.push(text::not_restored(lang, restored.failures.len() as u64));
                            for (path, reason) in &restored.failures {
                                lines.push(format!("{path}: {reason}"));
                            }
                        }
                        if restored.gone > 0 {
                            lines.push(text::versions_gone(lang, restored.gone));
                        }
                        for path in &restored.mismatched {
                            lines.push(text::record_mismatch(lang, path));
                        }
                        // Worth saying only when something is missing:
                        // what was restored is whole either way.
                        if restored.unprotected && !restored.failures.is_empty() {
                            lines.push(text::restore_unprotected(lang).to_owned());
                        }
                        let tone = if whole { Tone::Good } else { Tone::Bad };
                        (tone, lines)
                    }
                    Err(ReadFailure::NeedsWords) => {
                        restore.needs_words = true;
                        (Tone::Bad, vec![text::unlock_detail(lang).to_owned()])
                    }
                    Err(ReadFailure::Other(reason)) => (Tone::Bad, vec![sentence(&reason)]),
                });
                Vec::new()
            }
            Input::Owner(purpose, outcome) => match outcome {
                Ok(()) => {
                    self.model.dialog = None;
                    self.model.notice =
                        Some((Tone::Good, text::done(self.model.lang, &purpose).to_owned()));
                    self.model.restore.needs_words = false;
                    let mut effects = self.reload_facts();
                    if purpose == Purpose::Unlock || self.model.restore.backups.is_some() {
                        effects.extend(self.reload_backups());
                    }
                    if purpose != Purpose::Unlock {
                        // The agent learns of it now and not at its next
                        // look at the account, a quarter of an hour on:
                        // the tray and the headline follow the agent.
                        effects.push(Effect::Nudge);
                    }
                    effects
                }
                Err(reason) => {
                    if let Some(Dialog::Words { busy, error, .. }) = &mut self.model.dialog {
                        *busy = false;
                        *error = Some(sentence(&reason));
                    }
                    Vec::new()
                }
            },
            Input::FolderChosen(outcome) => match outcome {
                Ok(Some(path)) => self.ask(Request::AddRoot { path }),
                Ok(None) => Vec::new(),
                Err(_) => {
                    self.model.notice =
                        Some((Tone::Bad, text::chooser_failed(self.model.lang).to_owned()));
                    Vec::new()
                }
            },
            Input::DestinationChosen(outcome) => {
                match outcome {
                    Ok(Some(path)) => self.model.restore.destination = path,
                    Ok(None) => {}
                    Err(_) => {
                        self.model.notice =
                            Some((Tone::Bad, text::chooser_failed(self.model.lang).to_owned()));
                    }
                }
                Vec::new()
            }
        }
    }

    /// Closing the window ends nothing but what was being typed: words
    /// that are on the screen do not wait in a window nobody sees.
    fn close_window(&mut self) -> Vec<Effect> {
        if !matches!(self.model.dialog, Some(Dialog::Words { busy: true, .. })) {
            self.model.dialog = None;
        }
        if self.model.setup.as_ref().is_some_and(|setup| !setup.busy) {
            self.model.setup = None;
        }
        vec![Effect::CloseWindow]
    }

    fn act(&mut self, action: Action) -> Vec<Effect> {
        // The tray offers these while a claim is on its way too: what is
        // on the screen then is not thrown away.
        let setting_up = self.model.setup.as_ref().is_some_and(|setup| setup.busy);
        if setting_up && matches!(action, Action::SetUp | Action::RecoverAccess) {
            return Vec::new();
        }
        match action {
            Action::SetUp => {
                self.model.setup = Some(Setup::new());
                Vec::new()
            }
            Action::RecoverAccess => {
                self.model.setup = Some(Setup {
                    server_url: self.model.status.server_url.clone().unwrap_or_default(),
                    alias: self.model.status.alias.clone().unwrap_or_default(),
                    step: SetupStep::EnterWords {
                        input: String::new(),
                    },
                    busy: false,
                    error: None,
                });
                Vec::new()
            }
            Action::AddFolder => self.go(Screen::Folders),
            // A rescan is also what tries the keyring and the server
            // again at once.
            Action::BackUpNow | Action::Retry => self.ask(Request::Rescan),
            Action::Resume => self.ask(Request::Resume),
            Action::ReviewProblems => self.go(Screen::Activity),
            // Space comes back when versions are removed, and that is
            // asked for where the versions are listed.
            Action::ReviewStorage => {
                self.model.restore.tab = RestoreTab::Files;
                self.go(Screen::Restore)
            }
            Action::ReviewPending => {
                self.model.restore.tab = RestoreTab::Pending;
                self.go(Screen::Restore)
            }
            Action::ReviewClosure => self.go(Screen::Settings),
        }
    }

    fn view(&mut self, message: Message) -> Vec<Effect> {
        match message {
            Message::Go(screen) => return self.go(screen),
            Message::Act(action) => return self.act(action),
            Message::Refresh => {
                let mut effects = self.reload_facts();
                if self.model.screen == Screen::Restore {
                    effects.extend(self.reload_backups());
                }
                return effects;
            }
            Message::DismissNotice => self.model.notice = None,

            Message::FolderInput(path) => self.model.folder_input = path,
            Message::AddTypedFolder => {
                let path = self.model.folder_input.trim();
                if !path.is_empty() && !self.model.busy {
                    let path = PathBuf::from(path);
                    return self.ask(Request::AddRoot { path });
                }
            }
            Message::ChooseFolder => return vec![Effect::ChooseFolder],
            Message::AskRemoveFolder(path) => {
                self.model.dialog = Some(Dialog::RemoveFolder { path });
            }
            Message::AskConfirmEmpty(path) => {
                self.model.dialog = Some(Dialog::ConfirmEmpty { path });
            }
            Message::Pause => return self.ask(Request::Pause),
            Message::Resume => return self.ask(Request::Resume),
            Message::DismissIssues(kind) => return self.ask(Request::Dismiss { kind }),
            Message::ShowAllActivity(all) => self.model.activity_all = all,

            Message::SetupServer(url) => {
                if let Some(setup) = &mut self.model.setup {
                    setup.server_url = url;
                }
            }
            Message::SetupAlias(alias) => {
                if let Some(setup) = &mut self.model.setup {
                    setup.alias = alias;
                }
            }
            Message::SetupContinue => return self.setup_continue(),
            Message::SetupBack => {
                if let Some(setup) = &mut self.model.setup {
                    setup.error = None;
                    setup.step = match std::mem::replace(&mut setup.step, SetupStep::Server) {
                        SetupStep::ConfirmWords {
                            words, positions, ..
                        } => SetupStep::ShowWords {
                            words,
                            positions,
                            written_down: false,
                            copied: false,
                        },
                        // The words shown were sent nowhere: going back
                        // drops them, and the next try makes new ones.
                        _ => SetupStep::Server,
                    };
                }
            }
            Message::SetupCopyWords => {
                if let Some(Setup {
                    step: SetupStep::ShowWords { words, copied, .. },
                    ..
                }) = &mut self.model.setup
                {
                    *copied = true;
                    return vec![Effect::CopyWords(words.join(" "))];
                }
            }
            Message::SetupWrittenDown(written) => {
                if let Some(Setup {
                    step: SetupStep::ShowWords { written_down, .. },
                    ..
                }) = &mut self.model.setup
                {
                    *written_down = written;
                }
            }
            Message::SetupAnswer(slot, answer) => {
                if let Some(Setup {
                    step: SetupStep::ConfirmWords { answers, .. },
                    ..
                }) = &mut self.model.setup
                    && let Some(place) = answers.get_mut(slot)
                {
                    *place = answer;
                }
            }
            Message::SetupWords(words) => {
                if let Some(Setup {
                    step: SetupStep::EnterWords { input },
                    ..
                }) = &mut self.model.setup
                {
                    *input = words;
                }
            }
            Message::SetupRecoverInstead => {
                if let Some(setup) = &mut self.model.setup {
                    setup.error = None;
                    setup.step = SetupStep::EnterWords {
                        input: String::new(),
                    };
                }
            }
            Message::SetupCancel => self.model.setup = None,

            Message::RestoreTab(tab) => self.model.restore.tab = tab,
            Message::RestoreRoot(root) => {
                let restore = &mut self.model.restore;
                restore.root = root;
                restore.folder.clear();
                restore.search.clear();
                restore.open_file = None;
            }
            Message::RestoreFolder(folder) => {
                self.model.restore.folder = folder;
                self.model.restore.search.clear();
            }
            Message::RestoreSearch(search) => self.model.restore.search = search,
            Message::RestoreShowDeleted(show) => self.model.restore.show_deleted = show,
            Message::RestoreSelect(file, on) => {
                let selected = &mut self.model.restore.selected;
                selected.retain(|&other| other != file);
                if on {
                    selected.push(file);
                }
            }
            Message::RestoreOpenFile(file) => self.model.restore.open_file = file,
            Message::RestoreDestination(path) => self.model.restore.destination = path,
            Message::ChooseDestination => return vec![Effect::ChooseDestination],
            Message::RestoreSelected => {
                let restore = &self.model.restore;
                let Some(backups) = &restore.backups else {
                    return Vec::new();
                };
                // Of each file the newest version that has content: of a
                // deleted file, what it held before it was deleted.
                let version_ids: Vec<String> = restore
                    .selected
                    .iter()
                    .filter_map(|&file| backups.files.get(file))
                    .filter_map(|file| {
                        file.versions
                            .iter()
                            .find(|version| matches!(version.what, VersionWhat::Content { .. }))
                    })
                    .map(|version| version.version_id.clone())
                    .collect();
                return self.restore(version_ids);
            }
            Message::RestoreVersion { file, version } => {
                let version_ids = self
                    .model
                    .restore
                    .backups
                    .as_ref()
                    .and_then(|backups| backups.files.get(file))
                    .and_then(|file| file.versions.get(version))
                    .map(|version| vec![version.version_id.clone()])
                    .unwrap_or_default();
                return self.restore(version_ids);
            }
            Message::AskWords(purpose) => {
                self.model.dialog = Some(Dialog::Words {
                    purpose,
                    input: String::new(),
                    busy: false,
                    error: None,
                });
            }

            Message::Theme(theme) => {
                self.settings.theme = theme;
                self.apply_appearance();
                return vec![Effect::SaveSettings(self.settings)];
            }
            Message::Language(choice) => {
                self.settings.lang = choice;
                self.apply_appearance();
                return vec![Effect::SaveSettings(self.settings)];
            }
            Message::AskQuit => self.model.dialog = Some(Dialog::Quit),
            Message::StartAtLogin(on) => {
                if self.model.start_at_login_asked.is_none() {
                    self.model.start_at_login_asked = Some(on);
                    return vec![Effect::StartAtLogin(on)];
                }
            }
            Message::NotAtLogin => {
                self.settings.start_at_login = Some(false);
                self.model.start_at_login = Some(false);
                return vec![Effect::SaveSettings(self.settings)];
            }

            Message::DialogInput(words) => {
                if let Some(Dialog::Words { input, .. }) = &mut self.model.dialog {
                    *input = words;
                }
            }
            Message::DialogConfirm => match self.model.dialog.take() {
                Some(Dialog::FirstClose) => return self.close_window(),
                Some(Dialog::Quit) => return vec![Effect::Quit],
                Some(Dialog::RemoveFolder { path }) => {
                    return self.ask(Request::RemoveRoot {
                        path: PathBuf::from(path),
                    });
                }
                Some(Dialog::ConfirmEmpty { path }) => {
                    return self.ask(Request::ConfirmEmptyRoot {
                        path: PathBuf::from(path),
                    });
                }
                Some(Dialog::Words {
                    purpose,
                    input,
                    busy,
                    ..
                }) => {
                    let ready = !busy && !input.trim().is_empty();
                    let effect = Effect::Owner {
                        purpose: purpose.clone(),
                        words: input.clone(),
                        protection_days: self
                            .model
                            .lifecycle
                            .as_ref()
                            .map(|lifecycle| lifecycle.policy.deletion_protection_days),
                    };
                    self.model.dialog = Some(Dialog::Words {
                        purpose,
                        input,
                        busy: busy || ready,
                        error: None,
                    });
                    if ready {
                        return vec![effect];
                    }
                }
                None => {}
            },
            Message::DialogCancel => {
                if !matches!(self.model.dialog, Some(Dialog::Words { busy: true, .. })) {
                    self.model.dialog = None;
                }
            }
            Message::QuitNow => return vec![Effect::Quit],
        }
        Vec::new()
    }

    fn restore(&mut self, version_ids: Vec<String>) -> Vec<Effect> {
        let lang = self.model.lang;
        let restore = &mut self.model.restore;
        let destination = restore.destination.trim().to_owned();
        if restore.restoring {
            return Vec::new();
        }
        if version_ids.is_empty() {
            restore.report = Some((Tone::Bad, vec![text::nothing_to_restore(lang).to_owned()]));
            return Vec::new();
        }
        // Nothing typed is said too, not passed over. "~/Restored" or
        // "Restored" would be made below wherever the program was
        // started, in a directory the owner would not find.
        if !Path::new(&destination).is_absolute() {
            restore.report = Some((
                Tone::Bad,
                vec![text::destination_not_whole(lang).to_owned()],
            ));
            return Vec::new();
        }
        restore.restoring = true;
        restore.report = None;
        vec![Effect::Restore {
            version_ids,
            destination,
        }]
    }

    fn setup_continue(&mut self) -> Vec<Effect> {
        let lang = self.model.lang;
        let Some(setup) = &mut self.model.setup else {
            return Vec::new();
        };
        if setup.busy {
            return Vec::new();
        }
        setup.error = None;
        let url = setup.server_url.trim().to_owned();
        let alias = setup.alias.trim().to_owned();
        match &mut setup.step {
            SetupStep::Server => {
                if url.is_empty() {
                    setup.error = Some(text::address_needed(lang).to_owned());
                    return Vec::new();
                }
                setup.busy = true;
                vec![Effect::Probe { url, alias }]
            }
            SetupStep::ShowWords {
                words,
                positions,
                written_down,
                ..
            } => {
                if *written_down {
                    setup.step = SetupStep::ConfirmWords {
                        words: std::mem::take(words),
                        positions: *positions,
                        answers: Default::default(),
                    };
                }
                Vec::new()
            }
            SetupStep::ConfirmWords {
                words,
                positions,
                answers,
            } => {
                let right = positions
                    .iter()
                    .zip(answers.iter())
                    .all(|(position, answer)| {
                        words
                            .get(*position)
                            .is_some_and(|word| answer.trim().eq_ignore_ascii_case(word))
                    });
                if !right {
                    setup.error = Some(text::words_mismatch(lang).to_owned());
                    return Vec::new();
                }
                setup.busy = true;
                vec![Effect::Claim {
                    url,
                    alias,
                    words: words.clone(),
                }]
            }
            SetupStep::EnterWords { input } => {
                if input.trim().is_empty() {
                    return Vec::new();
                }
                setup.busy = true;
                vec![Effect::Enroll {
                    url,
                    alias,
                    words: input.clone(),
                }]
            }
            SetupStep::Occupied => Vec::new(),
        }
    }
}

/// The agent and the server answer in lowercase fragments; a notice is a
/// sentence.
fn sentence(reason: &str) -> String {
    let mut chars = reason.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut sentence: String = first.to_uppercase().chain(chars).collect();
    if !sentence.ends_with(['.', '!', '?']) {
        sentence.push('.');
    }
    sentence
}

/// Carries the selection and the open file over to a list that was read
/// again: the same files have other places in it.
fn keep_places(restore: &mut RestoreState, new: &Backups) {
    let Some(old) = &restore.backups else {
        restore.selected.clear();
        restore.open_file = None;
        return;
    };
    let place = |index: usize| {
        let file = old.files.get(index)?;
        let root = old.roots.get(file.root)?;
        new.files
            .iter()
            .position(|other| other.path == file.path && new.roots.get(other.root) == Some(root))
    };
    let selected = restore
        .selected
        .iter()
        .filter_map(|&index| place(index))
        .collect();
    let open_file = restore.open_file.and_then(place);
    let root = old
        .roots
        .get(restore.root)
        .and_then(|label| new.roots.iter().position(|other| other == label));
    restore.selected = selected;
    restore.open_file = open_file;
    if let Some(root) = root {
        restore.root = root;
    } else {
        restore.root = 0;
        restore.folder.clear();
    }
}

#[cfg(test)]
mod tests {
    use bakkit_agent::agent::RootStatus;
    use bakkit_protocol::{
        AccountState, Footprint, LifecyclePolicy, RetentionSettings, VersionCounts,
    };

    use super::*;
    use crate::model::{BackedUpFile, Keeping, Version};

    const NOW: i64 = 1_796_300_000;

    fn status(state: AgentState) -> Status {
        Status {
            state,
            detail: None,
            server_url: Some("https://backup.example.org".to_owned()),
            alias: Some("desk".to_owned()),
            roots: vec![RootStatus {
                id: "aa".repeat(16),
                path: "/home/ada/Documents".to_owned(),
                files: 3,
                waiting_for_rescan: false,
                unavailable: None,
            }],
            queued_paths: 0,
            spooled_versions: 0,
            spool_bytes: 0,
            spool_budget: 1 << 30,
            last_commit_seq: Some(7),
            last_commit_at: Some(NOW - 60),
            pending_versions: 0,
            next_removal_at: None,
            issues: Vec::new(),
            keys_open: true,
            working_on: None,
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
                retained: 3,
                pending: 0,
                held: 0,
                purging: 0,
                next_eligible_at: None,
            },
            bytes: Footprint {
                retained_bytes: 1000,
                held_bytes: 0,
                pending_bytes: 0,
                other_bytes: 0,
                stored_bytes: 1000,
                reserved_bytes: 0,
                quota_bytes: Some(100_000),
            },
            removal_suspended: false,
            last_commit_seq: Some(3),
            last_event_id: Some(0),
        }
    }

    fn session(state: AgentState) -> Session {
        Session::new(
            Settings::default(),
            status(state),
            Clock::fixed(NOW, 0),
            Lang::En,
        )
    }

    fn click(session: &mut Session, message: Message) -> Vec<Effect> {
        session.update(Input::View(message))
    }

    fn words() -> Vec<String> {
        (0..24).map(|number| format!("word{number}")).collect()
    }

    fn version(id: &str, what: VersionWhat) -> Version {
        Version {
            version_id: id.to_owned(),
            commit_seq: 1,
            received_at: Some(NOW),
            what,
            keeping: Keeping::Kept,
        }
    }

    fn backups(paths: &[&str]) -> Backups {
        Backups {
            roots: vec!["/home/ada/Documents".to_owned()],
            files: paths
                .iter()
                .map(|path| BackedUpFile {
                    root: 0,
                    path: (*path).to_owned(),
                    versions: vec![
                        version(&format!("{path}-new"), VersionWhat::Deleted),
                        version(
                            &format!("{path}-old"),
                            VersionWhat::Content {
                                size: 1,
                                link: false,
                            },
                        ),
                    ],
                })
                .collect(),
            read_at: NOW,
        }
    }

    #[test]
    fn a_free_account_is_claimed_only_after_the_words_were_given_back() {
        let mut session = session(AgentState::InitialSetup);
        click(&mut session, Message::Act(Action::SetUp));
        click(
            &mut session,
            Message::SetupServer(" https://backup.example.org ".into()),
        );
        click(&mut session, Message::SetupAlias("desk".into()));
        assert_eq!(
            click(&mut session, Message::SetupContinue),
            [Effect::Probe {
                url: "https://backup.example.org".into(),
                alias: "desk".into()
            }]
        );
        // A second press while the server is asked asks nothing.
        assert!(click(&mut session, Message::SetupContinue).is_empty());
        assert_eq!(
            session.update(Input::Probed(Ok(Probe::Free))),
            [Effect::NewWords]
        );
        session.update(Input::NewWords {
            words: words(),
            positions: [0, 5, 23],
        });

        // Not written down: the step does not move.
        assert!(click(&mut session, Message::SetupContinue).is_empty());
        assert!(matches!(
            session.model.setup.as_ref().unwrap().step,
            SetupStep::ShowWords { .. }
        ));
        // Copying them is not yet having them written down.
        assert_eq!(
            click(&mut session, Message::SetupCopyWords),
            [Effect::CopyWords(words().join(" "))]
        );
        assert!(matches!(
            session.model.setup.as_ref().unwrap().step,
            SetupStep::ShowWords {
                copied: true,
                written_down: false,
                ..
            }
        ));
        click(&mut session, Message::SetupWrittenDown(true));
        click(&mut session, Message::SetupContinue);
        assert!(click(&mut session, Message::SetupCopyWords).is_empty());

        click(&mut session, Message::SetupAnswer(0, "word0".into()));
        click(&mut session, Message::SetupAnswer(1, "wrong".into()));
        click(&mut session, Message::SetupAnswer(2, " WORD23 ".into()));
        assert!(click(&mut session, Message::SetupContinue).is_empty());
        assert!(session.model.setup.as_ref().unwrap().error.is_some());

        click(&mut session, Message::SetupAnswer(1, "word5".into()));
        assert_eq!(
            click(&mut session, Message::SetupContinue),
            [Effect::Claim {
                url: "https://backup.example.org".into(),
                alias: "desk".into(),
                words: words()
            }]
        );

        session.update(Input::SetUp(Ok(())));
        assert_eq!(session.model.setup, None);
        assert_eq!(session.model.screen, Screen::Folders);
    }

    #[test]
    fn an_account_somebody_else_claimed_leads_to_the_words_that_open_it() {
        let mut session = session(AgentState::InitialSetup);
        click(&mut session, Message::Act(Action::SetUp));
        click(
            &mut session,
            Message::SetupServer("https://backup.example.org".into()),
        );
        click(&mut session, Message::SetupContinue);
        session.update(Input::Probed(Ok(Probe::Free)));
        session.update(Input::NewWords {
            words: words(),
            positions: [0, 1, 2],
        });
        click(&mut session, Message::SetupWrittenDown(true));
        click(&mut session, Message::SetupContinue);
        for slot in 0..3 {
            click(
                &mut session,
                Message::SetupAnswer(slot, format!("word{slot}")),
            );
        }
        click(&mut session, Message::SetupContinue);
        session.update(Input::SetUp(Err(SetupFailure::Occupied)));
        assert_eq!(
            session.model.setup.as_ref().unwrap().step,
            SetupStep::Occupied
        );

        click(&mut session, Message::SetupRecoverInstead);
        click(&mut session, Message::SetupWords("some words".into()));
        assert_eq!(
            click(&mut session, Message::SetupContinue),
            [Effect::Enroll {
                url: "https://backup.example.org".into(),
                alias: String::new(),
                words: "some words".into()
            }]
        );
    }

    #[test]
    fn the_first_close_explains_and_later_ones_just_close() {
        let mut session = session(AgentState::IdleProtected);
        let effects = session.update(Input::CloseRequested);
        assert_eq!(session.model.dialog, Some(Dialog::FirstClose));
        assert_eq!(
            effects,
            [Effect::SaveSettings(Settings {
                close_explained: true,
                ..Settings::default()
            })]
        );
        assert_eq!(
            click(&mut session, Message::DialogConfirm),
            [Effect::CloseWindow]
        );
        assert_eq!(session.update(Input::CloseRequested), [Effect::CloseWindow]);

        click(&mut session, Message::AskQuit);
        assert_eq!(session.model.dialog, Some(Dialog::Quit));
        assert_eq!(click(&mut session, Message::DialogConfirm), [Effect::Quit]);
    }

    #[test]
    fn closing_the_window_drops_words_that_were_being_typed() {
        let mut session = session(AgentState::IdleProtected);
        session.settings.close_explained = true;
        click(&mut session, Message::AskWords(Purpose::CloseAccount));
        click(&mut session, Message::DialogInput("secret words".into()));
        session.update(Input::CloseRequested);
        assert_eq!(session.model.dialog, None);
    }

    #[test]
    fn an_owners_operation_takes_the_words_and_drops_them_when_it_is_done() {
        let mut session = session(AgentState::IdleProtected);
        let purpose = Purpose::Recall {
            version_id: "ab".repeat(16),
            path: "notes.txt".into(),
        };
        click(&mut session, Message::AskWords(purpose.clone()));
        // Nothing typed: nothing asked.
        assert!(click(&mut session, Message::DialogConfirm).is_empty());
        click(&mut session, Message::DialogInput("the words".into()));
        assert_eq!(
            click(&mut session, Message::DialogConfirm),
            [Effect::Owner {
                purpose: purpose.clone(),
                words: "the words".into(),
                protection_days: None
            }]
        );
        // While the server is asked, neither a second request nor a way out.
        assert!(click(&mut session, Message::DialogConfirm).is_empty());
        click(&mut session, Message::DialogCancel);
        assert!(session.model.dialog.is_some());

        session.update(Input::Owner(purpose.clone(), Err("TOO_LATE".into())));
        assert!(matches!(
            &session.model.dialog,
            Some(Dialog::Words {
                busy: false,
                error: Some(_),
                ..
            })
        ));

        click(&mut session, Message::DialogConfirm);
        let effects = session.update(Input::Owner(purpose, Ok(())));
        assert_eq!(session.model.dialog, None);
        assert_eq!(effects, [Effect::LoadFacts, Effect::Nudge]);
        assert_eq!(session.model.notice.as_ref().unwrap().0, Tone::Good);
        assert!(!session.model.busy);
    }

    #[test]
    fn restoring_a_deleted_file_takes_what_it_held_before() {
        let mut session = session(AgentState::IdleProtected);
        assert_eq!(
            click(&mut session, Message::Go(Screen::Restore)),
            [Effect::LoadBackups]
        );
        session.update(Input::Backups(Ok(backups(&["a.txt", "b.txt"]))));
        click(&mut session, Message::RestoreSelect(1, true));
        // No destination: nothing is restored, and that is said.
        assert!(click(&mut session, Message::RestoreSelected).is_empty());
        assert_eq!(
            session.model.restore.report,
            Some((
                Tone::Bad,
                vec![text::destination_not_whole(Lang::En).to_owned()]
            ))
        );
        click(&mut session, Message::RestoreDestination("/tmp/out".into()));
        assert_eq!(
            click(&mut session, Message::RestoreSelected),
            [Effect::Restore {
                version_ids: vec!["b.txt-old".into()],
                destination: "/tmp/out".into()
            }]
        );
        assert!(click(&mut session, Message::RestoreSelected).is_empty());

        session.update(Input::Restored(Ok(Restored {
            files: 0,
            bytes: 0,
            failures: vec![("b.txt".into(), "the file exists".into())],
            gone: 0,
            mismatched: Vec::new(),
            unprotected: true,
            directory: "/tmp/out".into(),
        })));
        let (tone, lines) = session.model.restore.report.clone().unwrap();
        assert_eq!(tone, Tone::Bad);
        assert_eq!(
            lines,
            [
                "Not restored: 1 file.",
                "b.txt: the file exists",
                text::restore_unprotected(Lang::En)
            ]
        );

        // A version the server removed since the list was read is not
        // passed over in silence.
        session.update(Input::Restored(Ok(Restored {
            files: 4,
            bytes: 40,
            failures: Vec::new(),
            gone: 1,
            mismatched: vec!["c.txt".into()],
            unprotected: false,
            directory: "/tmp/out".into(),
        })));
        let (tone, lines) = session.model.restore.report.clone().unwrap();
        assert_eq!(tone, Tone::Bad);
        assert_eq!(
            lines,
            [
                text::restored(Lang::En, 4, "/tmp/out"),
                text::versions_gone(Lang::En, 1),
                text::record_mismatch(Lang::En, "c.txt")
            ]
        );
    }

    #[test]
    fn a_destination_that_is_not_a_whole_path_is_refused() {
        let mut session = session(AgentState::IdleProtected);
        click(&mut session, Message::Go(Screen::Restore));
        session.update(Input::Backups(Ok(backups(&["a.txt", "b.txt"]))));
        click(&mut session, Message::RestoreSelect(1, true));
        for typed in ["~/Restored", "Restored", "./out"] {
            click(&mut session, Message::RestoreDestination(typed.into()));
            assert!(click(&mut session, Message::RestoreSelected).is_empty());
            let (tone, lines) = session.model.restore.report.clone().unwrap();
            assert_eq!(tone, Tone::Bad);
            assert_eq!(lines, [text::destination_not_whole(Lang::En)]);
            assert!(!session.model.restore.restoring);
        }
    }

    #[test]
    fn commits_in_a_row_do_not_each_ask_the_server_again() {
        let mut session = session(AgentState::Uploading);
        let mut status = status(AgentState::Uploading);
        let mut tick = |session: &mut Session, seconds: i64, seq: u64| {
            status.last_commit_seq = Some(seq);
            session.update(Input::Tick {
                now: NOW + seconds,
                status: Some(status.clone()),
            })
        };
        assert_eq!(tick(&mut session, 0, 7), [Effect::LoadFacts]);
        session.update(Input::Facts(Ok((lifecycle(), Vec::new()))));
        // A commit every few seconds: one read, then a pause.
        assert!(tick(&mut session, 2, 8).is_empty());
        assert!(tick(&mut session, 19, 12).is_empty());
        assert_eq!(tick(&mut session, 20, 13), [Effect::LoadFacts]);
        session.update(Input::Facts(Ok((lifecycle(), Vec::new()))));
        assert!(tick(&mut session, 25, 14).is_empty());
        // The last commit of the row is read after too.
        assert_eq!(tick(&mut session, 45, 14), [Effect::LoadFacts]);
        session.update(Input::Facts(Ok((lifecycle(), Vec::new()))));
        // Nothing new: only the age of what is shown asks again.
        assert!(tick(&mut session, 100, 14).is_empty());
    }

    #[test]
    fn a_setup_on_its_way_is_not_started_over_from_the_tray() {
        let mut session = session(AgentState::InitialSetup);
        click(&mut session, Message::Act(Action::SetUp));
        session.model.setup.as_mut().unwrap().busy = true;
        session.model.setup.as_mut().unwrap().alias = "desk".into();
        assert!(click(&mut session, Message::Act(Action::SetUp)).is_empty());
        assert!(click(&mut session, Message::Act(Action::RecoverAccess)).is_empty());
        assert_eq!(session.model.setup.as_ref().unwrap().alias, "desk");
    }

    #[test]
    fn while_the_keyring_is_shut_the_window_does_not_ask_it() {
        let mut shut = status(AgentState::Locked);
        shut.keys_open = false;
        let mut session = Session::new(
            Settings::default(),
            shut.clone(),
            Clock::fixed(NOW, 0),
            Lang::En,
        );
        let tick = |session: &mut Session, seconds: i64, status: &Status| {
            session.update(Input::Tick {
                now: NOW + seconds,
                status: Some(status.clone()),
            })
        };
        // Reading the account would open the device's keys: a prompt a
        // minute for as long as the keyring stays shut.
        assert!(tick(&mut session, 0, &shut).is_empty());
        assert!(tick(&mut session, 3600, &shut).is_empty());
        assert!(click(&mut session, Message::Go(Screen::Restore)).is_empty());
        assert!(click(&mut session, Message::Refresh).is_empty());
        // The agent got its keys: now, and what was waited for.
        let open = status(AgentState::IdleProtected);
        assert_eq!(
            tick(&mut session, 3601, &open),
            [Effect::LoadFacts, Effect::LoadBackups]
        );
    }

    #[test]
    fn an_answer_asked_for_before_a_change_is_thrown_away() {
        let mut session = session(AgentState::IdleProtected);
        let idle = status(AgentState::IdleProtected);
        assert_eq!(
            session.update(Input::Tick {
                now: NOW,
                status: Some(idle)
            }),
            [Effect::LoadFacts]
        );
        click(&mut session, Message::Go(Screen::Restore));
        // Both answers are on their way when the owner changes something.
        let purpose = Purpose::CloseAccount;
        assert_eq!(
            session.update(Input::Owner(purpose, Ok(()))),
            [Effect::Nudge]
        );
        assert!(click(&mut session, Message::Refresh).is_empty());
        // The old answers say what was true before: not shown, asked anew.
        assert_eq!(
            session.update(Input::Facts(Err(ReadFailure::Other("old".into())))),
            [Effect::LoadFacts]
        );
        assert_eq!(session.model.lifecycle_error, None);
        assert_eq!(
            session.update(Input::Backups(Err(ReadFailure::NeedsWords))),
            [Effect::LoadBackups]
        );
        assert!(!session.model.restore.needs_words);
        // The new ones count.
        session.update(Input::Backups(Err(ReadFailure::NeedsWords)));
        assert!(session.model.restore.needs_words);
        session.update(Input::Facts(Err(ReadFailure::Other("new".into()))));
        assert_eq!(session.model.lifecycle_error.as_deref(), Some("new"));
    }

    #[test]
    fn the_first_close_does_not_hide_the_answer_to_the_words() {
        let mut session = session(AgentState::IdleProtected);
        click(&mut session, Message::AskWords(Purpose::CloseAccount));
        click(&mut session, Message::DialogInput("the words".into()));
        assert_eq!(click(&mut session, Message::DialogConfirm).len(), 1);
        // The window's close button while the server is asked.
        assert!(session.update(Input::CloseRequested).is_empty());
        assert!(!session.settings.close_explained);
        session.update(Input::Owner(
            Purpose::CloseAccount,
            Err("POLICY_MISMATCH".into()),
        ));
        assert!(matches!(
            &session.model.dialog,
            Some(Dialog::Words {
                busy: false,
                error: Some(_),
                ..
            })
        ));
        // With the answer seen, the close is explained as ever.
        click(&mut session, Message::DialogCancel);
        assert_eq!(session.update(Input::CloseRequested).len(), 1);
        assert_eq!(session.model.dialog, Some(Dialog::FirstClose));
    }

    #[test]
    fn a_list_read_again_keeps_the_selection_on_the_same_files() {
        let mut session = session(AgentState::IdleProtected);
        click(&mut session, Message::Go(Screen::Restore));
        session.update(Input::Backups(Ok(backups(&["a.txt", "b.txt"]))));
        click(&mut session, Message::RestoreSelect(1, true));
        click(&mut session, Message::RestoreOpenFile(Some(0)));
        assert_eq!(
            click(&mut session, Message::Refresh),
            [Effect::LoadFacts, Effect::LoadBackups]
        );
        session.update(Input::Backups(Ok(backups(&["0.txt", "b.txt"]))));
        assert_eq!(session.model.restore.selected, [1]);
        assert_eq!(session.model.restore.open_file, None);
    }

    #[test]
    fn a_device_whose_key_is_refused_asks_for_the_words_to_read() {
        let mut session = session(AgentState::ClosurePending);
        click(&mut session, Message::Go(Screen::Restore));
        session.update(Input::Backups(Err(ReadFailure::NeedsWords)));
        assert!(session.model.restore.needs_words);
        // Coming back to the screen does not ask the server in vain.
        click(&mut session, Message::Go(Screen::Overview));
        assert!(click(&mut session, Message::Go(Screen::Restore)).is_empty());

        click(&mut session, Message::AskWords(Purpose::Unlock));
        click(&mut session, Message::DialogInput("the words".into()));
        click(&mut session, Message::DialogConfirm);
        let effects = session.update(Input::Owner(Purpose::Unlock, Ok(())));
        assert_eq!(effects, [Effect::LoadFacts, Effect::LoadBackups]);
    }

    #[test]
    fn the_servers_side_is_read_at_the_start_after_a_backup_and_not_all_the_time() {
        let mut session = session(AgentState::IdleProtected);
        let tick = |session: &mut Session, now, seq| {
            session.update(Input::Tick {
                now,
                status: Some(Status {
                    last_commit_seq: Some(seq),
                    ..status(AgentState::IdleProtected)
                }),
            })
        };
        assert_eq!(tick(&mut session, NOW, 7), [Effect::LoadFacts]);
        // Still being read.
        assert!(tick(&mut session, NOW + 1, 8).is_empty());
        session.update(Input::Facts(Err(ReadFailure::Other("no route".into()))));
        assert_eq!(session.model.lifecycle_error.as_deref(), Some("no route"));
        assert!(tick(&mut session, NOW + 30, 8).is_empty());
        assert_eq!(
            tick(&mut session, NOW + 1 + FACTS_RETRY, 8),
            [Effect::LoadFacts]
        );
    }

    #[test]
    fn nothing_is_asked_of_the_server_before_the_device_is_set_up() {
        let mut session = session(AgentState::InitialSetup);
        let effects = session.update(Input::Tick {
            now: NOW,
            status: Some(status(AgentState::InitialSetup)),
        });
        assert!(effects.is_empty());
        assert!(click(&mut session, Message::Go(Screen::Restore)).is_empty());
    }

    #[test]
    fn a_refused_request_is_said_and_a_folder_added_empties_the_field() {
        let mut session = session(AgentState::IdleProtected);
        click(
            &mut session,
            Message::FolderInput(" /home/ada/Music ".into()),
        );
        let request = Request::AddRoot {
            path: "/home/ada/Music".into(),
        };
        assert_eq!(
            click(&mut session, Message::AddTypedFolder),
            [Effect::Request(request.clone())]
        );
        assert!(session.model.busy);
        session.update(Input::Requested(
            request.clone(),
            Err("the folder lies inside one that is backed up already".into()),
        ));
        assert!(!session.model.busy);
        assert_eq!(
            session.model.notice,
            Some((
                Tone::Bad,
                "The folder lies inside one that is backed up already.".into()
            ))
        );
        assert_eq!(session.model.folder_input, " /home/ada/Music ");

        session.update(Input::Requested(request, Ok(None)));
        assert_eq!(session.model.folder_input, "");
        assert_eq!(session.model.notice, None);
    }

    #[test]
    fn the_theme_and_language_follow_the_choice_and_are_saved() {
        let mut session = session(AgentState::IdleProtected);
        session.update(Input::SystemDark(true));
        assert_eq!(session.model.tokens, DARK);
        let effects = click(&mut session, Message::Theme(ThemeChoice::Light));
        assert_eq!(session.model.tokens, LIGHT);
        assert_eq!(
            effects,
            [Effect::SaveSettings(Settings {
                theme: ThemeChoice::Light,
                ..Settings::default()
            })]
        );
        click(&mut session, Message::Language(LangChoice::Czech));
        assert_eq!(session.model.lang, Lang::Cs);
    }

    #[test]
    fn starting_at_login_is_asked_for_once_and_what_was_granted_is_kept() {
        let mut session = session(AgentState::IdleProtected);
        assert_eq!(session.model.start_at_login, None);
        assert_eq!(
            click(&mut session, Message::StartAtLogin(true)),
            [Effect::StartAtLogin(true)]
        );
        // The portal's dialog is open: a second click asks nothing.
        assert_eq!(click(&mut session, Message::StartAtLogin(true)), []);

        // Refused.
        let effects = session.update(Input::StartedAtLogin(Ok(false)));
        let refused = Settings {
            start_at_login: Some(false),
            ..Settings::default()
        };
        assert_eq!(effects, [Effect::SaveSettings(refused)]);
        assert_eq!(session.model.start_at_login, Some(false));
        assert_eq!(
            session.model.notice,
            Some((Tone::Bad, text::start_at_login_refused(Lang::En).to_owned()))
        );

        // Asked again in Settings, and granted.
        click(&mut session, Message::StartAtLogin(true));
        let effects = session.update(Input::StartedAtLogin(Ok(true)));
        assert_eq!(
            effects,
            [Effect::SaveSettings(Settings {
                start_at_login: Some(true),
                ..Settings::default()
            })]
        );
        assert_eq!(session.model.start_at_login, Some(true));

        // Turned off: that is no refusal.
        session.model.notice = None;
        assert_eq!(
            click(&mut session, Message::StartAtLogin(false)),
            [Effect::StartAtLogin(false)]
        );
        session.update(Input::StartedAtLogin(Ok(false)));
        assert_eq!(session.model.start_at_login, Some(false));
        assert_eq!(session.model.notice, None);
    }

    #[test]
    fn not_now_is_an_answer_and_a_failure_is_not() {
        let mut session = session(AgentState::IdleProtected);
        click(&mut session, Message::StartAtLogin(true));
        assert_eq!(
            session.update(Input::StartedAtLogin(Err("no portal".to_owned()))),
            []
        );
        // Still unanswered: the question stays.
        assert_eq!(session.model.start_at_login, None);
        assert!(matches!(session.model.notice, Some((Tone::Bad, _))));

        let effects = click(&mut session, Message::NotAtLogin);
        assert_eq!(session.model.start_at_login, Some(false));
        assert_eq!(
            effects,
            [Effect::SaveSettings(Settings {
                start_at_login: Some(false),
                ..Settings::default()
            })]
        );
    }
}
