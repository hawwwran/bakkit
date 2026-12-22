// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a frame of the window is drawn from, and what the user can ask
//! for. The screens are functions of [`Model`] that produce [`Message`]s;
//! they touch neither the agent nor the server, which is what lets every
//! state be drawn without either.

use bakkit_agent::agent::Status;
use bakkit_protocol::{LifecycleEvent, LifecycleStatus, RemovalReason};

use crate::facts::Action;
use crate::text::{Clock, Lang};
use crate::theme::{Tokens, Tone};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Screen {
    #[default]
    Overview,
    Folders,
    Restore,
    Activity,
    Settings,
}

impl Screen {
    pub const ALL: [Self; 5] = [
        Self::Overview,
        Self::Folders,
        Self::Restore,
        Self::Activity,
        Self::Settings,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LangChoice {
    #[default]
    System,
    English,
    Czech,
}

impl LangChoice {
    pub const fn resolve(self, system: Lang) -> Lang {
        match self {
            Self::System => system,
            Self::English => Lang::En,
            Self::Czech => Lang::Cs,
        }
    }
}

/// Setting a device up, one step at a time (DESIGN.md, "Onboarding and
/// recovery").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    pub server_url: String,
    pub alias: String,
    pub step: SetupStep,
    /// A request to the server or the keyring is under way.
    pub busy: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupStep {
    /// Where the server is. Nothing secret is asked for yet.
    Server,
    /// The account is free: the generated words, to be written down.
    ShowWords {
        words: Vec<String>,
        /// Which three words the next step asks for.
        positions: [usize; 3],
        written_down: bool,
        /// They were put on the clipboard.
        copied: bool,
    },
    /// Three of the words, asked for by position.
    ConfirmWords {
        words: Vec<String>,
        positions: [usize; 3],
        answers: [String; 3],
    },
    /// The account has a repository: the words that open it.
    EnterWords { input: String },
    /// Somebody else claimed the account between the question and the
    /// claim.
    Occupied,
}

impl Setup {
    pub fn new() -> Self {
        Self {
            server_url: String::new(),
            alias: String::new(),
            step: SetupStep::Server,
            busy: false,
            error: None,
        }
    }
}

impl Default for Setup {
    fn default() -> Self {
        Self::new()
    }
}

/// What the recovery words are asked for. Each is one request to the
/// server; the words are dropped when it is answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    RemoveVersion {
        version_id: String,
        path: String,
    },
    Recall {
        version_id: String,
        path: String,
    },
    ReleaseHold {
        version_id: String,
        path: String,
    },
    CloseAccount,
    CancelClosure,
    /// Reading the backups while the device's own key is not accepted.
    Unlock,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    /// The window is closed for the first time: it says what goes on.
    FirstClose,
    RemoveFolder {
        path: String,
    },
    ConfirmEmpty {
        path: String,
    },
    Quit,
    Words {
        purpose: Purpose,
        input: String,
        busy: bool,
        error: Option<String>,
    },
}

/// One version of a file, newest first in [`BackedUpFile::versions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub version_id: String,
    pub commit_seq: u64,
    /// Unix seconds of the server's clock, when it could be parsed.
    pub received_at: Option<i64>,
    pub what: VersionWhat,
    pub keeping: Keeping,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionWhat {
    Content {
        size: u64,
        link: bool,
    },
    /// The device recorded that the file was deleted.
    Deleted,
    /// On record, and its content cannot be read.
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeping {
    Kept,
    /// Waiting to be removed, not before the time given.
    Pending {
        not_before: Option<i64>,
        reason: Option<RemovalReason>,
        /// When the removal was asked for or decided, where the server's
        /// events say it for this one version.
        requested_at: Option<i64>,
    },
    /// The server has begun removing it.
    BeingRemoved,
    Held,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackedUpFile {
    pub root: usize,
    pub path: String,
    pub versions: Vec<Version>,
}

impl BackedUpFile {
    /// Whether the newest version says that the file was deleted.
    pub fn deleted(&self) -> bool {
        matches!(
            self.versions.first().map(|version| &version.what),
            Some(VersionWhat::Deleted)
        )
    }
}

/// What the server has, as the window last read it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Backups {
    /// A label per root: the folder's path on this device when the agent
    /// knows the root, a short ID otherwise.
    pub roots: Vec<String>,
    pub files: Vec<BackedUpFile>,
    pub read_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RestoreTab {
    #[default]
    Files,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RestoreState {
    pub tab: RestoreTab,
    pub backups: Option<Backups>,
    pub loading: bool,
    pub error: Option<String>,
    /// The device's key is not accepted: the recovery words are needed
    /// to read.
    pub needs_words: bool,
    pub root: usize,
    /// The folder shown, relative to the root; empty for the root itself.
    pub folder: String,
    pub search: String,
    pub show_deleted: bool,
    /// Indexes into [`Backups::files`].
    pub selected: Vec<usize>,
    /// The file whose versions are listed.
    pub open_file: Option<usize>,
    pub destination: String,
    pub restoring: bool,
    pub report: Option<(Tone, Vec<String>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub lang: Lang,
    pub tokens: Tokens,
    pub clock: Clock,
    /// Logical width of the window, which decides between the sidebar and
    /// the row of tabs.
    pub width: f32,
    pub screen: Screen,
    pub status: Status,
    pub lifecycle: Option<LifecycleStatus>,
    /// Why the server's side of the picture is missing, when it is.
    pub lifecycle_error: Option<String>,
    pub events: Vec<LifecycleEvent>,
    pub setup: Option<Setup>,
    pub folder_input: String,
    pub restore: RestoreState,
    pub activity_all: bool,
    pub theme_choice: ThemeChoice,
    pub lang_choice: LangChoice,
    /// `None` until the user has answered whether Bakkit starts at login.
    pub start_at_login: Option<bool>,
    /// What was asked for while the desktop is asking the user.
    pub start_at_login_asked: Option<bool>,
    pub dialog: Option<Dialog>,
    /// The outcome of the last thing the user asked for. It stays until
    /// it is dismissed or replaced: nothing is said by a toast that goes
    /// away on its own.
    pub notice: Option<(Tone, String)>,
    /// A request to the agent is under way.
    pub busy: bool,
    pub version: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Go(Screen),
    Act(Action),
    Refresh,
    DismissNotice,

    FolderInput(String),
    AddTypedFolder,
    ChooseFolder,
    AskRemoveFolder(String),
    AskConfirmEmpty(String),
    Pause,
    Resume,
    DismissIssues(String),
    ShowAllActivity(bool),

    SetupServer(String),
    SetupAlias(String),
    SetupContinue,
    SetupBack,
    SetupCopyWords,
    SetupWrittenDown(bool),
    SetupAnswer(usize, String),
    SetupWords(String),
    SetupRecoverInstead,
    SetupCancel,

    RestoreTab(RestoreTab),
    RestoreRoot(usize),
    RestoreFolder(String),
    RestoreSearch(String),
    RestoreShowDeleted(bool),
    RestoreSelect(usize, bool),
    RestoreOpenFile(Option<usize>),
    RestoreDestination(String),
    ChooseDestination,
    RestoreSelected,
    RestoreVersion {
        file: usize,
        version: usize,
    },
    AskWords(Purpose),

    Theme(ThemeChoice),
    Language(LangChoice),
    StartAtLogin(bool),
    /// "Not now" to the question whether Bakkit starts at login.
    NotAtLogin,
    AskQuit,

    DialogInput(String),
    DialogConfirm,
    DialogCancel,
    /// The second button of the first-close notice.
    QuitNow,
}
