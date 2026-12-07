// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the window asks of the agent, the server and the disk (ADR 0012,
//! section 3). Every function here may take as long as a network request
//! or a keyring prompt takes, so none is called from the thread that
//! draws.
//!
//! The device's key reads; anything that removes needs the recovery
//! words, which are taken as an argument, used for one request and
//! dropped. The one exception is reading while the device's key is not
//! accepted: the keys the words open then stay in memory until the
//! process ends.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use bakkit_agent::agent::{
    self, AccountRecord, DeviceAccess, HostError, InstanceLock, Request, SecretSource, Server,
    Service, SetupError, StateDir, Status, Timing,
};
use bakkit_agent::{
    Catalog, Change, Connection, FetchError, Kept, LoopbackHttp, ReadLease, envelope_credentials,
    recover, restore_to_directory,
};
use bakkit_core::{AccountId, FileKind, OsRandom, RecoverySecret, Repository};
use bakkit_protocol::{
    AccountState, Credential, Hex, LifecycleEvent, LifecycleStatus, Scope, VersionState,
};

use crate::model::{BackedUpFile, Backups, Keeping, Purpose, Version, VersionWhat};

/// Makes the keyring's handle anew for every use: the agent's thread owns
/// one, and the window's requests need their own.
pub type Keyring = Arc<dyn Fn() -> Box<dyn SecretSource> + Send + Sync>;

/// What the rest of the process is told about, from the socket's thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// A second start of the application asks this one to show itself.
    Activate,
    /// An agent ended: by a request to quit, by itself, or because a
    /// device is being set up ([`Backend::ended`] tells which).
    Ended,
}

pub type Notify = Arc<dyn Fn(Signal) + Send + Sync>;

/// What the recovery words opened for reading, kept until the process
/// ends. The management key they open as well is not kept: a window left
/// open can read and cannot remove.
struct Reader {
    account_id: AccountId,
    repository: Repository,
    read: Credential,
}

/// An agent on its thread, and the thread that answers its socket.
struct Running {
    service: Arc<Service>,
    socket: JoinHandle<()>,
    /// Set by the socket's thread before it says [`Signal::Ended`]: a
    /// thread is not "finished" yet while it says its last word.
    ended: Arc<AtomicBool>,
}

pub struct Backend {
    directory: StateDir,
    keyring: Keyring,
    timing: Timing,
    notify: Notify,
    /// The development mode of ADR 0006: plain HTTP to this computer's
    /// own addresses.
    loopback_http: LoopbackHttp,
    /// `None` only while a device is being set up.
    running: Mutex<Option<Running>>,
    /// The device's keys, once the vault was opened for a read. The
    /// agent's thread holds the same keys for as long as it runs.
    device: Mutex<Option<Arc<DeviceAccess>>>,
    reader: Mutex<Option<Arc<Reader>>>,
}

/// What the server says about an account before anything is set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// Nobody has claimed it: a repository can be created.
    Free,
    /// It has a repository: the recovery words connect this device.
    HasBackups,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupFailure {
    /// Somebody else claimed the account first.
    Occupied,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFailure {
    /// The server does not take the device's key (revoked, or the account
    /// is closing): the recovery words still read.
    NeedsWords,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Restored {
    pub files: u64,
    pub bytes: u64,
    /// Path and reason of every file that was not restored.
    pub failures: Vec<(String, String)>,
    /// Versions that were asked for and are not on the server any more:
    /// the list they were picked from was older than their removal.
    pub gone: u64,
    /// Restored files whose reference digest, as the server records it,
    /// is not the one the backing-up device signed.
    pub mismatched: Vec<String>,
    /// The server gave no read lease, or not for the whole restore: a
    /// removal that came due meanwhile was not held back.
    pub unprotected: bool,
    pub directory: PathBuf,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Backend {
    /// Makes this process the agent of the state directory and answers
    /// its socket.
    pub fn start(
        directory: StateDir,
        keyring: Keyring,
        timing: Timing,
        loopback_http: LoopbackHttp,
        notify: Notify,
    ) -> Result<Self, HostError> {
        let backend = Self {
            directory,
            keyring,
            timing,
            notify,
            loopback_http,
            running: Mutex::new(None),
            device: Mutex::new(None),
            reader: Mutex::new(None),
        };
        backend.launch()?;
        Ok(backend)
    }

    fn launch(&self) -> Result<(), HostError> {
        let service = Arc::new(Service::start(
            self.directory.clone(),
            (self.keyring)(),
            self.timing.clone(),
        )?);
        let ended = Arc::new(AtomicBool::new(false));
        let socket = std::thread::spawn({
            let service = Arc::clone(&service);
            let directory = self.directory.clone();
            let notify = Arc::clone(&self.notify);
            let ended = Arc::clone(&ended);
            move || {
                if let Err(error) = agent::serve(&service, &directory, || notify(Signal::Activate))
                {
                    eprintln!("bakkit: the control socket is not answered: {error}");
                }
                ended.store(true, Ordering::SeqCst);
                notify(Signal::Ended);
            }
        });
        *lock(&self.running) = Some(Running {
            service,
            socket,
            ended,
        });
        Ok(())
    }

    pub fn directory(&self) -> &StateDir {
        &self.directory
    }

    /// The program was started for a development server on this computer.
    pub fn allows_loopback_http(&self) -> bool {
        self.loopback_http == LoopbackHttp::Allow
    }

    fn service(&self) -> Option<Arc<Service>> {
        lock(&self.running)
            .as_ref()
            .map(|running| Arc::clone(&running.service))
    }

    /// The agent's state; `None` while a device is being set up.
    pub fn status(&self) -> Option<Status> {
        self.service().map(|service| service.status())
    }

    /// Whether the agent ended on its own: by `bakkit agent quit`, or by
    /// an error.
    pub fn ended(&self) -> bool {
        lock(&self.running).as_ref().is_some_and(|running| {
            running.ended.load(Ordering::SeqCst) || running.service.is_finished()
        })
    }

    /// Ends the agent after the file it is reading, and its socket.
    pub fn stop(&self) {
        let running = lock(&self.running).take();
        if let Some(running) = running {
            if let Err(error) = running.service.stop() {
                eprintln!("bakkit: the agent ended with an error: {error}");
            }
            let _ = running.socket.join();
        }
    }

    /// Passes a request to the agent; the message of a refusal is the
    /// error.
    pub fn request(&self, request: Request) -> Result<Option<String>, String> {
        let service = self.service().ok_or("Bakkit is being set up")?;
        let response = service.request(request);
        if response.ok {
            Ok(response.message)
        } else {
            Err(response.message.unwrap_or_default())
        }
    }

    fn account(&self) -> Result<AccountRecord, ReadFailure> {
        self.service()
            .and_then(|service| service.account().cloned())
            .ok_or_else(|| ReadFailure::Other("this computer is not set up yet".to_owned()))
    }

    /// Asks the server whether the account is free or has backups.
    pub fn probe(&self, url: &str, alias: &str) -> Result<Probe, String> {
        let accounts = agent::open_server(url, self.loopback_http, None)?;
        let account = accounts.lookup(alias).map_err(|error| error.to_string())?;
        match (account.state, account.repository_id) {
            (AccountState::Unclaimed, None) => Ok(Probe::Free),
            (AccountState::Active, Some(_)) => Ok(Probe::HasBackups),
            (state, _) => Err(format!(
                "the account is {state}; no computer can be connected to it now"
            )),
        }
    }

    /// New recovery words. Nothing is stored or sent: the words are shown
    /// and checked first, and [`Self::claim`] gets them back.
    pub fn new_words() -> Vec<String> {
        RecoverySecret::generate(&mut OsRandom)
            .words()
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// Claims the account with the words the user wrote down.
    pub fn claim(&self, url: &str, alias: &str, words: &[String]) -> Result<(), SetupFailure> {
        let recovery = RecoverySecret::parse(&words.join(" "))
            .map_err(|error| SetupFailure::Other(error.to_string()))?;
        self.set_up(url, alias, |directory, keyring, server| {
            let account = server.accounts.lookup(alias).map_err(SetupError::Server)?;
            agent::claim_account(directory, keyring, server, &account, &recovery)
        })
    }

    /// Connects this device to an account that has backups.
    pub fn enroll(&self, url: &str, alias: &str, words: &str) -> Result<(), SetupFailure> {
        let recovery =
            RecoverySecret::parse(words).map_err(|error| SetupFailure::Other(error.to_string()))?;
        self.set_up(url, alias, |directory, keyring, server| {
            agent::enroll_device(directory, keyring, server, &recovery)
        })
    }

    /// Runs a setup with the agent stopped, which has the vault and the
    /// account record open, and starts the agent again whatever came of
    /// it.
    fn set_up(
        &self,
        url: &str,
        alias: &str,
        work: impl FnOnce(&StateDir, &dyn SecretSource, Server<'_>) -> Result<(), SetupError>,
    ) -> Result<(), SetupFailure> {
        let other = SetupFailure::Other;
        let url = url.trim();
        let keyring = (self.keyring)();
        // Asked first: without it the keys have nowhere to go.
        keyring
            .secret()
            .map_err(|reason| other(format!("nothing was set up: {reason}")))?;
        let accounts = agent::open_server(url, self.loopback_http, None).map_err(other)?;
        let server = Server {
            accounts: &accounts,
            url,
            allow_loopback_http: self.loopback_http == LoopbackHttp::Allow,
            alias,
        };
        self.stop();
        *lock(&self.device) = None;
        *lock(&self.reader) = None;
        let outcome = match self.own_lock() {
            Ok(_lock) => {
                work(&self.directory, keyring.as_ref(), server).map_err(|error| match error {
                    SetupError::AlreadyClaimed => SetupFailure::Occupied,
                    error => other(error.to_string()),
                })
            }
            Err(error) => Err(other(error.to_string())),
        };
        self.launch()
            .map_err(|error| other(format!("Bakkit could not start again: {error}")))?;
        outcome
    }

    fn device(&self, account: &AccountRecord) -> Result<Arc<DeviceAccess>, ReadFailure> {
        if let Some(device) = lock(&self.device).clone() {
            return Ok(device);
        }
        // Not under the lock: the keyring may take its time.
        let device = DeviceAccess::open(&self.directory, (self.keyring)().as_ref(), account)
            .map(Arc::new)
            .map_err(|error| ReadFailure::Other(error.to_string()))?;
        *lock(&self.device) = Some(Arc::clone(&device));
        Ok(device)
    }

    /// Runs `work` on a read session: with the keys the recovery words
    /// opened, when there are any, and with the device's own otherwise.
    fn read<T>(
        &self,
        work: impl FnOnce(&mut Connection<'_>, &Repository) -> T,
    ) -> Result<T, ReadFailure> {
        let account = self.account()?;
        let reader = lock(&self.reader).clone();
        let outcome = match reader {
            Some(reader) => {
                let accounts = agent::connect_server(&account).map_err(ReadFailure::Other)?;
                Connection::open(&accounts, reader.account_id, &reader.read, Scope::Read)
                    .map(|mut connection| work(&mut connection, &reader.repository))
            }
            None => self.device(&account)?.read(work),
        };
        outcome.map_err(|error| match error {
            FetchError::Refused {
                status: 401 | 403, ..
            } => ReadFailure::NeedsWords,
            error
                if error.is_refusal("KEY_NOT_AUTHORIZED")
                    || error.is_refusal("ACCOUNT_STATE_FORBIDS") =>
            {
                ReadFailure::NeedsWords
            }
            error => ReadFailure::Other(error.to_string()),
        })
    }

    /// The server's side of the picture: storage, policy, what waits to
    /// be removed, and its record of removals.
    pub fn account_facts(&self) -> Result<(LifecycleStatus, Vec<LifecycleEvent>), ReadFailure> {
        self.read(|connection, _| {
            let lifecycle = connection.lifecycle()?;
            let events = connection.events_after(0)?;
            Ok::<_, FetchError>((lifecycle, events))
        })?
        .map_err(|error| ReadFailure::Other(error.to_string()))
    }

    /// Everything the server has, as the Restore screen lists it.
    pub fn backups(&self, now: i64) -> Result<Backups, ReadFailure> {
        let local_roots = self.local_roots();
        self.read(|connection, repository| {
            let catalog =
                Catalog::load(connection, repository).map_err(|error| error.to_string())?;
            // A removal that was asked for says when; one the retention
            // decided is one of many in an event without a version.
            let requested: HashMap<String, i64> = connection
                .events_after(0)
                .unwrap_or_default()
                .into_iter()
                .filter(|event| event.kind == "removal_requested" || event.kind == "hold_released")
                .filter_map(|event| Some((event.version_id?.to_string(), event.created_at)))
                .collect();
            Ok::<_, String>(listed(&catalog, &local_roots, &requested, now))
        })?
        .map_err(ReadFailure::Other)
    }

    /// The instance lock after this process's own agent was stopped. Its
    /// service lets go of the lock when the last reader of its status
    /// does, which may be a moment after the agent ended.
    fn own_lock(&self) -> Result<InstanceLock, HostError> {
        let mut tries = 0;
        loop {
            match InstanceLock::take(&self.directory) {
                Err(HostError::AlreadyRunning) if tries < 40 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(50));
                }
                outcome => return outcome,
            }
        }
    }

    /// Restores the versions named below `destination`, each root in a
    /// directory named after its folder. Nothing that exists is replaced.
    pub fn restore(
        &self,
        version_ids: &[String],
        destination: &Path,
    ) -> Result<Restored, ReadFailure> {
        let local_roots = self.local_roots();
        self.read(|connection, repository| {
            // Before the versions are listed, so that what is listed is
            // what the lease covers.
            let mut lease = ReadLease::open(connection).ok();
            let outcome = Catalog::load(connection, repository)
                .map_err(|error| error.to_string())
                .map(|catalog| {
                    let names = root_directories(&catalog, &local_roots);
                    let mut restored = Restored {
                        directory: destination.to_owned(),
                        unprotected: lease.is_none(),
                        ..Restored::default()
                    };
                    let mut found = 0;
                    for version in catalog.versions() {
                        if !version_ids.contains(&version.version_id.to_string()) {
                            continue;
                        }
                        let Change::Content {
                            manifest_id,
                            manifest,
                            reference_digest,
                        } = &version.change
                        else {
                            continue;
                        };
                        found += 1;
                        // A lease lasts an hour unless it is renewed.
                        if let Some(held) = lease.as_mut() {
                            match held.keep(connection) {
                                Ok(Kept::Unbroken) => {}
                                Ok(Kept::Replaced) => restored.unprotected = true,
                                Err(_) => {
                                    lease = None;
                                    restored.unprotected = true;
                                }
                            }
                        }
                        let directory = destination.join(&names[&version.root_id.to_string()]);
                        let outcome = std::fs::create_dir_all(&directory)
                            .map_err(|error| format!("{}: {error}", directory.display()))
                            .and_then(|()| {
                                restore_to_directory(repository, connection, manifest, &directory)
                                    .map_err(|error| error.to_string())
                            });
                        match outcome {
                            Ok((_, references)) => {
                                restored.files += 1;
                                restored.bytes += manifest.size;
                                if references.digest(*manifest_id) != *reference_digest {
                                    restored.mismatched.push(manifest.relative_path.clone());
                                }
                            }
                            Err(reason) => restored
                                .failures
                                .push((manifest.relative_path.clone(), reason)),
                        }
                    }
                    restored.gone = (version_ids.len() as u64).saturating_sub(found);
                    restored
                });
            if let Some(lease) = lease {
                lease.release(connection);
            }
            outcome
        })?
        .map_err(ReadFailure::Other)
    }

    /// The folders this device backs up, by the ID of their root.
    fn local_roots(&self) -> HashMap<String, String> {
        self.status()
            .map(|status| {
                status
                    .roots
                    .into_iter()
                    .map(|root| (root.id, root.path))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// One operation that only the owner of the recovery words may ask
    /// for. `Ok` carries nothing: what was done is what was asked.
    pub fn as_owner(
        &self,
        purpose: &Purpose,
        words: &str,
        protection_days: Option<u32>,
    ) -> Result<(), String> {
        let account = self.account().map_err(|failure| match failure {
            ReadFailure::Other(reason) => reason,
            ReadFailure::NeedsWords => String::new(),
        })?;
        let recovery = RecoverySecret::parse(words).map_err(|error| error.to_string())?;
        let accounts = agent::connect_server(&account)?;
        let recovered =
            recover(&accounts, &account.alias, &recovery).map_err(|error| error.to_string())?;
        let (management, _) = envelope_credentials(&recovered.secrets);
        let id = recovered.account_id;
        let version = |version_id: &str| {
            version_id
                .parse::<Hex<16>>()
                .map_err(|_| "this version's ID is not one the server would know".to_owned())
        };
        let done = match purpose {
            Purpose::Unlock => {
                let (_, read) = envelope_credentials(&recovered.secrets);
                *lock(&self.reader) = Some(Arc::new(Reader {
                    account_id: recovered.account_id,
                    repository: Repository::new(
                        recovered.account_id,
                        recovered.repository_id,
                        &recovered.secrets,
                    ),
                    read,
                }));
                return Ok(());
            }
            Purpose::RemoveVersion { version_id, .. } => accounts
                .schedule_removal(id, &management, version(version_id)?)
                .map(drop),
            Purpose::Recall { version_id, .. } => accounts
                .recall_version(id, &management, version(version_id)?)
                .map(drop),
            Purpose::ReleaseHold { version_id, .. } => accounts
                .release_hold(id, &management, version(version_id)?)
                .map(drop),
            Purpose::CloseAccount => {
                let days = protection_days
                    .ok_or("the server's protection period is not known yet; read the account's state again")?;
                accounts.schedule_closure(id, &management, days).map(drop)
            }
            Purpose::CancelClosure => accounts.cancel_closure(id, &management).map(drop),
        };
        done.map_err(|error| explained(&error))
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a refusal of an owner's operation means, in a sentence.
fn explained(error: &FetchError) -> String {
    let FetchError::Refused { code, .. } = error else {
        return error.to_string();
    };
    match code.as_str() {
        "TOO_LATE" => "The server has begun the removal, and that cannot be stopped.".to_owned(),
        "VERSION_NOT_FOUND" => "The server has no such version any more.".to_owned(),
        "VERSION_HELD" => "The version is held. Release the hold before asking for its removal.".to_owned(),
        "VERSION_NOT_PENDING" => "The version is part of the normal history; there is nothing to recall.".to_owned(),
        "ACCOUNT_STATE_FORBIDS" => {
            "The account's state does not allow this. While an account is closing, cancel the closure first.".to_owned()
        }
        "POLICY_MISMATCH" => "The server's protection period changed. Read the account's state again.".to_owned(),
        "STALE_STATE" => "The account changed while this ran. Try again.".to_owned(),
        _ => error.to_string(),
    }
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

/// The directory each root is restored into: the name of its folder on
/// this device, with the root's ID where two folders share a name or
/// the folder is not one of this device's.
fn root_directories(
    catalog: &Catalog,
    local_roots: &HashMap<String, String>,
) -> HashMap<String, String> {
    let name_of = |root_id: &str| {
        local_roots
            .get(root_id)
            .and_then(|path| Path::new(path).file_name())
            .map(|name| name.to_string_lossy().into_owned())
    };
    let mut ids: Vec<String> = catalog
        .versions()
        .iter()
        .map(|version| version.root_id.to_string())
        .collect();
    ids.sort();
    ids.dedup();
    ids.iter()
        .map(|root_id| {
            let directory = match name_of(root_id) {
                Some(name)
                    if ids
                        .iter()
                        .filter(|other| name_of(other).as_ref() == Some(&name))
                        .count()
                        == 1 =>
                {
                    name
                }
                Some(name) => format!("{name}-{}", short(root_id)),
                None => format!("folder-{}", short(root_id)),
            };
            (root_id.clone(), directory)
        })
        .collect()
}

/// `2026-12-03 10:04:05.123456` in UTC, as the server writes the time of
/// receipt; the fraction may be missing.
fn unix_seconds(received_at: &str) -> Option<i64> {
    chrono::NaiveDateTime::parse_from_str(received_at, "%Y-%m-%d %H:%M:%S%.f")
        .ok()
        .map(|at| at.and_utc().timestamp())
}

/// The catalog as files with their versions, newest first.
fn listed(
    catalog: &Catalog,
    local_roots: &HashMap<String, String>,
    requested: &HashMap<String, i64>,
    now: i64,
) -> Backups {
    let mut root_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut roots = Vec::new();
    let mut files: BTreeMap<(usize, String), BackedUpFile> = BTreeMap::new();
    // Oldest first, so that a deletion finds the path its file had.
    for version in catalog.versions() {
        let root_id = version.root_id.to_string();
        let root = *root_index.entry(root_id.clone()).or_insert_with(|| {
            roots.push(
                local_roots
                    .get(&root_id)
                    .cloned()
                    // A folder of another computer, or one no longer
                    // selected here: the ID is all there is to show.
                    .unwrap_or_else(|| format!("#{}", short(&root_id))),
            );
            roots.len() - 1
        });
        let file_id = version.file_id.to_string();
        let file = files
            .entry((root, file_id.clone()))
            .or_insert_with(|| BackedUpFile {
                root,
                path: format!("#{}", short(&file_id)),
                versions: Vec::new(),
            });
        let what = match &version.change {
            Change::Content { manifest, .. } => {
                file.path.clone_from(&manifest.relative_path);
                VersionWhat::Content {
                    size: manifest.size,
                    link: matches!(manifest.kind, FileKind::Symlink { .. }),
                }
            }
            Change::Deleted => VersionWhat::Deleted,
            Change::Unreadable => VersionWhat::Unreadable,
        };
        let version_id = version.version_id.to_string();
        let keeping = match version.state {
            VersionState::Retained => Keeping::Kept,
            VersionState::Held => Keeping::Held,
            VersionState::Purging => Keeping::BeingRemoved,
            VersionState::Pending => Keeping::Pending {
                not_before: version.eligible_at,
                reason: version.reason,
                requested_at: requested.get(&version_id).copied(),
            },
        };
        file.versions.insert(
            0,
            Version {
                version_id,
                commit_seq: version.commit_seq,
                received_at: unix_seconds(&version.received_at),
                what,
                keeping,
            },
        );
    }
    let mut files: Vec<BackedUpFile> = files.into_values().collect();
    files.sort_by(|a, b| (a.root, &a.path).cmp(&(b.root, &b.path)));
    Backups {
        roots,
        files,
        read_at: now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_time_of_receipt_is_read_with_and_without_its_fraction() {
        assert_eq!(
            unix_seconds("2026-01-01 12:00:00.000000"),
            Some(1_767_268_800)
        );
        assert_eq!(unix_seconds("2026-01-01 12:00:00"), Some(1_767_268_800));
        assert_eq!(unix_seconds("2026-01-01T12:00:00Z"), None);
        assert_eq!(unix_seconds(""), None);
    }
}
