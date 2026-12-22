// SPDX-License-Identifier: AGPL-3.0-or-later
//! The background agent (ADR 0011): backs the selected folders up without
//! anyone asking, and says truthfully how that is going.
//!
//! [`Agent`] is the whole of it except the process around it: it is told
//! the time and does one bounded round of work. [`host`] runs it as the one
//! agent of a user's session and answers the control socket.

mod access;
mod control;
mod engine;
mod host;
mod keys;
mod local_state;
mod roots;
mod setup;
mod spool;
#[cfg(test)]
mod testing;
mod watch;

use std::fmt;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;

use bakkit_core::{AccountId, REPOSITORY_FORMAT_VERSION, Repository, RepositoryId};
use bakkit_protocol::{AccountState, Credential, Role, Scope};
use serde::{Deserialize, Serialize};

pub use access::{AccessError, DeviceAccess};
pub use control::{ControlError, Request, Response, request};
pub use engine::{Timing, issue};
pub use host::{HostError, InstanceLock, Service, run, serve};
pub use keys::{AccountRecord, KeyError, NoSecret, SecretSource, StateDir};
pub use local_state::{Issue, StateError};
pub use roots::RootError;
pub use setup::{Server, SetupError, claim_account, enroll_device};

pub use crate::activity::{Activity, WorkingOn};

use bakkit_client::Connection;
use bakkit_client::RepositoryIdentity;
use bakkit_client::{AccountClient, Session};
use bakkit_client::{FetchError, fetch_capabilities};
use bakkit_client::{LoopbackHttp, ServerUrl};
use engine::{Engine, Link, Scan, Trouble};
use local_state::LocalState;
use watch::{Change, Watcher};

const DEFAULT_SPOOL_BUDGET: u64 = 1024 * 1024 * 1024;
/// How long the agent sleeps when nothing is waiting.
const IDLE: i64 = 3600;
/// How soon the keyring is asked again when there was none to ask: at the
/// start of a session the portal may not be up yet.
const UNLOCK_RETRY: i64 = 30;
/// And when it was there and gave no usable secret. Asking a locked
/// keyring puts a prompt on the screen; one that was dismissed should not
/// come back by itself in half a minute.
const LOCKED_RETRY: i64 = 900;
const FIRST_RECONNECT: i64 = 15;
const LONGEST_RECONNECT: i64 = 300;

/// The one state the agent is in: the first of these that applies, so that
/// a finished upload does not hide a revoked key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AgentState {
    InitialSetup,
    Locked,
    AccessRevoked,
    ClosurePending,
    CorruptionDetected,
    QuotaBlocked,
    Error,
    Paused,
    Offline,
    Scanning,
    Uploading,
    IdleProtected,
}

impl fmt::Display for AgentState {
    /// The name the plan and the control socket use.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InitialSetup => "INITIAL_SETUP",
            Self::Locked => "LOCKED",
            Self::AccessRevoked => "ACCESS_REVOKED",
            Self::ClosurePending => "CLOSURE_PENDING",
            Self::CorruptionDetected => "CORRUPTION_DETECTED",
            Self::QuotaBlocked => "QUOTA_BLOCKED",
            Self::Error => "ERROR",
            Self::Paused => "PAUSED",
            Self::Offline => "OFFLINE",
            Self::Scanning => "SCANNING",
            Self::Uploading => "UPLOADING",
            Self::IdleProtected => "IDLE_PROTECTED",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootStatus {
    /// The root's ID as the server's records name it, in hex.
    #[serde(default)]
    pub id: String,
    pub path: String,
    pub files: u64,
    pub waiting_for_rescan: bool,
    /// Why the folder is not trusted to show what exists, if it is not.
    pub unavailable: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub state: AgentState,
    /// What the state alone does not say: why locked, why offline.
    pub detail: Option<String>,
    pub server_url: Option<String>,
    pub alias: Option<String>,
    pub roots: Vec<RootStatus>,
    /// Paths waiting to be looked at.
    pub queued_paths: u64,
    /// Versions captured while offline and not sent yet.
    pub spooled_versions: u64,
    pub spool_bytes: u64,
    pub spool_budget: u64,
    pub last_commit_seq: Option<u64>,
    /// Unix seconds of this device's clock.
    pub last_commit_at: Option<i64>,
    /// Versions waiting out the server's deletion-protection delay.
    pub pending_versions: u64,
    /// Unix seconds of the server's clock.
    pub next_removal_at: Option<i64>,
    pub issues: Vec<Issue>,
    /// Whether the keyring gave the agent its keys. Until it has, whoever
    /// else asks the keyring puts a second prompt on the screen.
    #[serde(default)]
    pub keys_open: bool,
    /// The file being read at this moment. Only a running agent's own
    /// process knows.
    #[serde(default)]
    pub working_on: Option<WorkingOn>,
}

#[derive(Debug)]
pub enum AgentError {
    Io(std::io::Error),
    State(StateError),
}

impl From<StateError> for AgentError {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}

/// The keys in use, out of the vault.
struct Unlocked {
    credential: Credential,
    repository: Repository,
    identity: RepositoryIdentity,
    account_id: AccountId,
}

struct Offline {
    reason: String,
    retry_at: i64,
}

pub struct Agent {
    directory: StateDir,
    engine: Engine,
    secrets: Box<dyn SecretSource>,
    unlocked: Option<Unlocked>,
    locked: Option<String>,
    unlock_retry_at: i64,
    accounts: Option<AccountClient>,
    session: Option<Session>,
    offline: Option<Offline>,
    /// No work against the server before this time: quota, or an answer
    /// that made no sense.
    wait_until: i64,
    watcher: Option<Watcher>,
    next_rescan_at: i64,
    next_lifecycle_at: i64,
    /// The last pause before the server was asked again; zero after a
    /// round that went well.
    reconnect_pause: i64,
}

impl Agent {
    /// Opens the agent's state. Does not ask the keyring for anything yet.
    pub fn open(
        directory: StateDir,
        secrets: Box<dyn SecretSource>,
        timing: Timing,
    ) -> Result<Self, AgentError> {
        directory.create().map_err(AgentError::Io)?;
        let state = LocalState::open(&directory.database())?;
        let budget = state
            .integer("spool_budget")?
            .map_or(DEFAULT_SPOOL_BUDGET, |bytes| bytes as u64);
        let engine = Engine::new(
            state,
            directory.spool(),
            budget,
            directory.own_directories(),
            timing,
        )?;
        Ok(Self {
            directory,
            engine,
            secrets,
            unlocked: None,
            locked: None,
            unlock_retry_at: 0,
            accounts: None,
            session: None,
            offline: None,
            wait_until: 0,
            watcher: Watcher::new().ok(),
            next_rescan_at: 0,
            next_lifecycle_at: 0,
            reconnect_pause: 0,
        })
    }

    /// One round of work at the time `now` (Unix seconds). Returns when the
    /// next round is due if nothing happens before.
    ///
    /// Every pause is a time of the wall clock, so a machine that slept
    /// needs nothing of its own: the round after it finds due whatever
    /// came due meanwhile.
    pub fn run_once(&mut self, now: i64) -> Result<i64, AgentError> {
        self.take_changes(now)?;
        let Some(account) = AccountRecord::load(&self.engine.state)? else {
            return Ok(now + IDLE);
        };
        if self.unlocked.is_none() && !self.unlock(&account, now) {
            return Ok(self.unlock_retry_at);
        }
        if self.paused()? {
            return Ok(now + IDLE);
        }
        if now >= self.next_rescan_at {
            self.engine.state.set_rescan_everywhere()?;
            self.next_rescan_at = now + self.engine.timing.rescan_every;
        }
        let rescan_again = self.rescan_flagged(now)?;

        if self.engine.state.text("access")?.is_some() {
            if now >= self.next_lifecycle_at {
                self.next_lifecycle_at = now + self.engine.timing.lifecycle_every;
                self.check_access(&account, now)?;
            }
            if self.engine.state.text("access")?.is_some() {
                return Ok(self.next_lifecycle_at.min(self.next_rescan_at));
            }
        }
        if now < self.wait_until {
            return Ok(self.wait_until);
        }
        self.connect(&account, now)?;
        // The server just refused this device: nothing is captured for an
        // account that takes no writes.
        if self.engine.state.text("access")?.is_some() {
            return Ok(self.next_lifecycle_at.min(self.next_rescan_at).max(now));
        }

        let unlocked = self.unlocked.as_ref().expect("unlocked above");
        let mut connection = match (&self.accounts, self.session.take()) {
            (Some(accounts), Some(session)) => {
                Some(Connection::resume(accounts, &unlocked.credential, session))
            }
            _ => None,
        };
        let mut trouble = None;
        if let Some(connection) = connection.as_mut()
            && now >= self.next_lifecycle_at
        {
            self.next_lifecycle_at = now + self.engine.timing.lifecycle_every;
            trouble = self.engine.check_lifecycle(connection, now)?;
        }
        let mut more = false;
        if trouble.is_none() {
            let link = Link {
                repository: &unlocked.repository,
                identity: unlocked.identity,
                connection: connection.as_mut(),
            };
            let progress = self.engine.process(link, now)?;
            more = progress.more;
            trouble = progress.trouble;
        }
        let was_online = connection.is_some();
        self.session = connection.map(Connection::into_session);
        match trouble {
            None if was_online => {
                self.reconnect_pause = 0;
                self.engine.state.settle_kind(issue::QUOTA)?;
                self.engine.state.settle_kind(issue::ERROR)?;
            }
            None => {}
            Some(trouble) => {
                more = false;
                self.note_trouble(trouble, &account, now)?;
            }
        }

        let mut wake = now + IDLE;
        if more || rescan_again {
            wake = now;
        }
        if let Some(due) = self.engine.state.next_due()? {
            wake = wake.min(due.max(self.wait_until).max(now));
        }
        if self.engine.state.roots()?.iter().any(|root| root.rescan) {
            wake = wake.min(now + self.engine.timing.blocked);
        }
        if let Some(offline) = &self.offline {
            wake = wake.min(offline.retry_at.max(now));
        }
        // Offline, the next look at the lifecycle waits for the server.
        if self.session.is_some() {
            wake = wake.min(self.next_lifecycle_at.max(now));
        }
        Ok(wake.min(self.next_rescan_at))
    }

    /// Which account this device backs up to, once it is set up.
    pub fn account(&self) -> Result<Option<AccountRecord>, AgentError> {
        Ok(AccountRecord::load(&self.engine.state)?)
    }

    /// What the agent is reading right now, and the way to interrupt it,
    /// for another thread.
    pub fn activity(&self) -> Activity {
        self.engine.activity.clone()
    }

    /// The descriptor that becomes readable when a watched folder changes,
    /// for a host that sleeps until something happens.
    pub fn changes_fd(&self) -> Option<BorrowedFd<'_>> {
        self.watcher.as_ref().map(AsFd::as_fd)
    }

    fn take_changes(&mut self, now: i64) -> Result<(), StateError> {
        let Some(watcher) = self.watcher.as_mut() else {
            return Ok(());
        };
        let timing = &self.engine.timing;
        for change in watcher.changes() {
            match change {
                Change::Path {
                    root_id,
                    relative_path,
                } => self.engine.state.mark_dirty(
                    root_id,
                    &relative_path,
                    now,
                    timing.quiet,
                    timing.latest,
                )?,
                Change::Rescan(root_id) => self.engine.state.set_rescan(root_id, true)?,
                Change::RescanAll => self.engine.state.set_rescan_everywhere()?,
            }
        }
        Ok(())
    }

    fn unlock(&mut self, account: &AccountRecord, now: i64) -> bool {
        if now < self.unlock_retry_at {
            return false;
        }
        let binding = account.binding();
        match keys::open_keys(&self.directory, self.secrets.as_ref(), &binding) {
            Ok(keys) => {
                self.unlocked = Some(Unlocked {
                    credential: Credential::from_seed(Role::Device, keys.device_seed()),
                    repository: keys.repository(&binding),
                    identity: RepositoryIdentity {
                        repository_id: RepositoryId::from_bytes(account.repository_id.0),
                        epoch: account.epoch,
                    },
                    account_id: AccountId::from_bytes(account.account_id.0),
                });
                self.locked = None;
                true
            }
            Err(error) => {
                let pause = match error {
                    KeyError::Keyring(NoSecret::Unavailable(_)) => UNLOCK_RETRY,
                    _ => LOCKED_RETRY,
                };
                self.locked = Some(error.to_string());
                self.unlock_retry_at = now + pause;
                false
            }
        }
    }

    fn paused(&self) -> Result<bool, StateError> {
        Ok(self.engine.state.integer("paused")? == Some(1))
    }

    /// Rescans the roots that ask for it. True when one of them has to be
    /// scanned once more right away.
    fn rescan_flagged(&mut self, now: i64) -> Result<bool, StateError> {
        let mut again = false;
        for root in self.engine.state.roots()? {
            if !root.rescan {
                continue;
            }
            let Scan::Done(directories) = self.engine.rescan(&root, now)? else {
                continue;
            };
            let Some(watcher) = self.watcher.as_mut() else {
                continue;
            };
            match watcher.watch_root(root.root_id, Path::new(&root.path), &directories) {
                Ok(0) => self.engine.state.settle(issue::WATCH_LIMIT, &root.path)?,
                // What was created in a directory between its listing and
                // its watch was seen by neither.
                Ok(_) => {
                    self.engine.state.settle(issue::WATCH_LIMIT, &root.path)?;
                    self.engine.state.set_rescan(root.root_id, true)?;
                    again = true;
                }
                Err(error) => self.engine.state.state_issue(
                    issue::WATCH_LIMIT,
                    &root.path,
                    &format!(
                        "not every folder can be watched ({error}); changes there are found \
                         by the hourly rescan"
                    ),
                    now,
                )?,
            }
        }
        Ok(again)
    }

    /// Makes sure there is a session, or notes why there is none.
    fn connect(&mut self, account: &AccountRecord, now: i64) -> Result<(), StateError> {
        if self
            .offline
            .as_ref()
            .is_some_and(|offline| now < offline.retry_at)
        {
            return Ok(());
        }
        if self.accounts.is_none() {
            match connect_server(account) {
                Ok(accounts) => self.accounts = Some(accounts),
                Err(reason) => {
                    self.go_offline(reason, now);
                    return Ok(());
                }
            }
        }
        if self.session.is_none() {
            let (Some(accounts), Some(unlocked)) = (&self.accounts, &self.unlocked) else {
                return Ok(());
            };
            match accounts.open_session(unlocked.account_id, &unlocked.credential, Scope::Backup) {
                Ok(session) => self.session = Some(session),
                Err(error) => {
                    let trouble = Trouble::of(error);
                    return self.note_trouble(trouble, account, now);
                }
            }
        }
        self.offline = None;
        Ok(())
    }

    fn go_offline(&mut self, reason: String, now: i64) {
        // Counted from the last round that went well, not from the last
        // session: a server that signs devices in and fails their work is
        // not asked every fifteen seconds either.
        let pause = match self.reconnect_pause {
            0 => FIRST_RECONNECT,
            last => (last * 2).min(LONGEST_RECONNECT),
        };
        self.reconnect_pause = pause;
        self.session = None;
        self.offline = Some(Offline {
            reason,
            retry_at: now + pause,
        });
    }

    fn note_trouble(
        &mut self,
        trouble: Trouble,
        account: &AccountRecord,
        now: i64,
    ) -> Result<(), StateError> {
        match trouble {
            Trouble::Unreachable(error) => self.go_offline(error.to_string(), now),
            Trouble::Quota {
                required_bytes,
                available_bytes,
            } => {
                self.engine.state.state_issue(
                    issue::QUOTA,
                    "",
                    &format!(
                        "the account has no room for the next upload: {required_bytes} bytes \
                         are needed and {available_bytes} are free; nothing old is removed to \
                         make room"
                    ),
                    now,
                )?;
                self.wait_until = now + self.engine.timing.troubled_path;
            }
            Trouble::StorageUnavailable => {
                let reason = "the disk of the server is full or cannot be written; nothing old \
                              is removed to make room";
                self.engine
                    .state
                    .state_issue(issue::QUOTA, "", reason, now)?;
                // Until there is room, changes are captured on this device.
                self.go_offline(reason.to_owned(), now);
            }
            Trouble::Refused => {
                self.session = None;
                self.next_lifecycle_at = now + self.engine.timing.lifecycle_every;
                self.check_access(account, now)?;
                // The key is taken and the request was not: asking again
                // at once would get the same answer.
                if self.engine.state.text("access")?.is_none() && self.offline.is_none() {
                    self.engine.state.raise(
                        issue::ERROR,
                        "",
                        "the server refused a request of this device and accepts its key",
                        now,
                    )?;
                    self.wait_until = now + self.engine.timing.blocked;
                }
            }
            Trouble::Other(text) => {
                self.engine.state.raise(issue::ERROR, "", &text, now)?;
                self.wait_until = now + self.engine.timing.blocked;
            }
        }
        Ok(())
    }

    /// Finds out why the server does not take this device's key, or that
    /// it takes it again.
    fn check_access(&mut self, account: &AccountRecord, now: i64) -> Result<(), StateError> {
        // An agent that was started with the answer of an earlier run has
        // not talked to the server yet.
        if self.accounts.is_none() {
            match connect_server(account) {
                Ok(accounts) => self.accounts = Some(accounts),
                Err(reason) => {
                    self.go_offline(reason, now);
                    return Ok(());
                }
            }
        }
        let (Some(accounts), Some(unlocked)) = (&self.accounts, &self.unlocked) else {
            return Ok(());
        };
        let access = match accounts.lookup(&account.alias) {
            Err(error) => {
                self.go_offline(error.to_string(), now);
                return Ok(());
            }
            Ok(info) => match info.state {
                AccountState::ClosurePending => "closure-pending",
                AccountState::Purging | AccountState::Closed => "closed",
                AccountState::Unclaimed => "reset",
                AccountState::Active
                    if info.repository_id != Some(account.repository_id)
                        || info.epoch != account.epoch =>
                {
                    "reset"
                }
                AccountState::Active => {
                    match accounts.open_session(
                        unlocked.account_id,
                        &unlocked.credential,
                        Scope::Backup,
                    ) {
                        Ok(session) => {
                            self.session = Some(session);
                            self.engine.state.remove("access")?;
                            return Ok(());
                        }
                        Err(error) => match Trouble::of(error) {
                            Trouble::Unreachable(error) => {
                                self.go_offline(error.to_string(), now);
                                return Ok(());
                            }
                            _ => "revoked",
                        },
                    }
                }
            },
        };
        self.engine.state.set_text("access", access)
    }

    pub fn add_root(&mut self, directory: &Path, now: i64) -> Result<String, RootError> {
        let own = self.directory.own_directories();
        Ok(roots::add_root(&self.engine.state, directory, &own, now)?.path)
    }

    /// Stops backing a folder up. Its versions stay on the server as they
    /// are; nothing is recorded as deleted.
    pub fn remove_root(&mut self, directory: &Path) -> Result<String, RootError> {
        let root = roots::find_root(&self.engine.state, directory)?;
        if let Some(watcher) = self.watcher.as_mut() {
            watcher.forget_root(root.root_id);
        }
        self.engine.state.remove_root(root.root_id)?;
        for kind in [
            issue::ROOT_UNAVAILABLE,
            issue::UNREADABLE,
            issue::NOT_BACKED_UP,
            issue::WATCH_LIMIT,
        ] {
            self.engine.state.settle(kind, &root.path)?;
        }
        for kind in [
            issue::FILE_CHANGING,
            issue::FILE_UNREADABLE,
            issue::FILE_FAILED,
        ] {
            self.engine.state.settle_below(kind, &root.path)?;
        }
        Ok(root.path)
    }

    /// The user's word that an empty folder is empty because its files
    /// were deleted, and not because a drive is missing.
    pub fn confirm_empty_root(&mut self, directory: &Path, now: i64) -> Result<String, RootError> {
        let root = roots::find_root(&self.engine.state, directory)?;
        self.engine.state.set_empty_confirmed(root.root_id, true)?;
        self.engine.state.set_rescan(root.root_id, true)?;
        // Its paths waited for the root to come back; they wait no longer.
        self.engine.state.hurry(root.root_id, now)?;
        Ok(root.path)
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<(), AgentError> {
        Ok(self.engine.state.set_integer("paused", i64::from(paused))?)
    }

    /// Look at everything now. Also ends the wait before a locked keyring
    /// is asked again: the user is there.
    pub fn request_rescan(&mut self) -> Result<(), AgentError> {
        // Asked for by a person: the keyring, the server and the state of
        // the account are tried now, not when their pauses end.
        self.unlock_retry_at = 0;
        self.wait_until = 0;
        self.check_account_now();
        Ok(self.engine.state.set_rescan_everywhere()?)
    }

    /// The next round asks the server about the account instead of
    /// waiting for the quarter of an hour to pass: something was just
    /// changed there from this computer.
    pub fn check_account_now(&mut self) {
        self.next_lifecycle_at = 0;
        if let Some(offline) = &mut self.offline {
            offline.retry_at = 0;
        }
    }

    /// Takes a notice the user has read out of the list. An issue whose
    /// cause is still there comes back.
    pub fn dismiss(&mut self, kind: &str) -> Result<(), AgentError> {
        Ok(self.engine.state.settle_kind(kind)?)
    }

    pub fn set_spool_budget(&mut self, bytes: u64) -> Result<(), AgentError> {
        self.engine
            .state
            .set_integer("spool_budget", bytes as i64)?;
        self.engine.spool_budget = bytes;
        Ok(())
    }

    /// The server moved. Its identity has to be the one the device was set
    /// up with; that is checked when it is next asked.
    pub fn set_server_address(
        &mut self,
        url: &str,
        allow_loopback_http: bool,
    ) -> Result<(), AgentError> {
        if let Some(mut account) = AccountRecord::load(&self.engine.state)? {
            account.server_url = url.to_owned();
            account.allow_loopback_http = allow_loopback_http;
            account.store(&self.engine.state)?;
        }
        self.accounts = None;
        self.session = None;
        self.offline = None;
        self.reconnect_pause = 0;
        Ok(())
    }

    pub fn status(&self) -> Result<Status, AgentError> {
        let state = &self.engine.state;
        let account = AccountRecord::load(state)?;
        let mut roots = Vec::new();
        for root in state.roots()? {
            roots.push(RootStatus {
                id: root.root_id.to_string(),
                files: state.count_files(root.root_id)?,
                waiting_for_rescan: root.rescan,
                unavailable: self.engine.unavailable(&root)?,
                path: root.path,
            });
        }
        let issues = state.issues()?;
        let queued_paths = state.count_dirty()?;
        let spooled_versions = state.count_spool()?;
        let access = state.text("access")?;
        let has = |kind: &str| issues.iter().any(|issue| issue.kind == kind);
        let (agent_state, detail) = if account.is_none() {
            (AgentState::InitialSetup, None)
        } else if self.unlocked.is_none() && self.locked.is_some() {
            (AgentState::Locked, self.locked.clone())
        } else if let Some(access) = &access {
            match access.as_str() {
                "closure-pending" => (AgentState::ClosurePending, None),
                "closed" => (
                    AgentState::AccessRevoked,
                    Some("the account was closed".to_owned()),
                ),
                "reset" => (
                    AgentState::AccessRevoked,
                    Some(
                        "the server's administrator reset this account; the repository this \
                         device backed up to is no longer the account's"
                            .to_owned(),
                    ),
                ),
                _ => (
                    AgentState::AccessRevoked,
                    Some(
                        "the server no longer accepts this device's key; set the device up \
                         again with the recovery words"
                            .to_owned(),
                    ),
                ),
            }
        } else if has(issue::QUOTA) {
            (AgentState::QuotaBlocked, None)
        } else if has(issue::ERROR) {
            (AgentState::Error, None)
        } else if self.paused()? {
            (AgentState::Paused, None)
        } else if let Some(offline) = &self.offline {
            (AgentState::Offline, Some(offline.reason.clone()))
        } else if roots
            .iter()
            .any(|root| root.waiting_for_rescan && root.unavailable.is_none())
        {
            (AgentState::Scanning, None)
        } else if queued_paths > 0 || spooled_versions > 0 {
            (AgentState::Uploading, None)
        } else {
            (AgentState::IdleProtected, None)
        };
        Ok(Status {
            state: agent_state,
            detail,
            server_url: account.as_ref().map(|account| account.server_url.clone()),
            alias: account.map(|account| account.alias),
            roots,
            queued_paths,
            spooled_versions,
            spool_bytes: state.spool_bytes()?,
            spool_budget: self.engine.spool_budget,
            last_commit_seq: state.integer("last_commit_seq")?.map(|seq| seq as u64),
            last_commit_at: state.integer("last_commit_at")?,
            pending_versions: state.integer("pending_versions")?.unwrap_or(0) as u64,
            next_removal_at: state.integer("next_removal_at")?,
            issues,
            keys_open: self.unlocked.is_some(),
            working_on: self.engine.activity.working_on(),
        })
    }
}

/// Asks the server who it is. It has to be the server the device was set
/// up with: a session's signature is made for that one.
pub fn connect_server(account: &AccountRecord) -> Result<AccountClient, String> {
    let loopback = if account.allow_loopback_http {
        LoopbackHttp::Allow
    } else {
        LoopbackHttp::Refuse
    };
    open_server(&account.server_url, loopback, Some(&account.server_id))
}

/// A Bakkit server at `url` that this version can talk to. Plain HTTP is
/// taken for this computer's own addresses only, and only when allowed.
/// With `expected`, it has to be the server of that identity.
pub fn open_server(
    url: &str,
    loopback: LoopbackHttp,
    expected: Option<&str>,
) -> Result<AccountClient, String> {
    let server = ServerUrl::parse(url.trim(), loopback).map_err(|error| error.to_string())?;
    let capabilities =
        fetch_capabilities(&server).map_err(|error: FetchError| error.to_string())?;
    capabilities
        .check_compatible(REPOSITORY_FORMAT_VERSION)
        .map_err(|error| error.to_string())?;
    if expected.is_some_and(|expected| capabilities.server_id != expected) {
        return Err(format!(
            "{url} is another server than the one this device was set up with"
        ));
    }
    let server_id = capabilities
        .server_id
        .parse()
        .map_err(|_| "the server's identity is not in the form this version knows".to_owned())?;
    Ok(AccountClient::new(server, server_id))
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "the state directory: {error}"),
            Self::State(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for AgentError {}
