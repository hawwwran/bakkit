// SPDX-License-Identifier: AGPL-3.0-or-later
//! The background agent against a running Bakkit server and the real file
//! system and kernel (acceptance F01 to F06, F09 as far as a server is
//! needed, C10 and what the plan asks of M5 beyond them). Ignored by
//! default because they need the development stack; `scripts/verify` runs
//! them with `BAKKIT_TEST_SERVER` set. Every test claims its own account
//! (dev/config.dev.php lists them), so a stack serves one run.
//!
//! The agent is told the time. The tests move that time forward instead of
//! waiting; what they wait for in real time is only the server.

use std::collections::BTreeMap;
use std::fs::{self, File, Permissions};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bakkit_agent::agent::{
    Agent, AgentState, NoSecret, Request, RootError, SecretSource, Server, Service, SetupError,
    StateDir, Status, Timing, claim_account, enroll_device,
};
use bakkit_agent::{
    AccountClient, Catalog, Change, Connection, LoopbackHttp, ReadLease, ServerUrl,
    envelope_credentials, fetch_capabilities, recover, restore_tree,
};
use bakkit_core::{
    AccountId, OsRandom, RandomSource, RecoverySecret, Repository, VaultBinding, open_vault,
};
use bakkit_protocol::{AccountState, Credential, Scope, VersionState};
use zeroize::Zeroizing;

const KEYRING_SECRET: &[u8] = b"what the Secret portal would hand this application";

/// The desktop's keyring as a test sets it: unlocked, locked or absent.
struct Keyring(Result<&'static [u8], NoSecret>);

impl SecretSource for Keyring {
    fn secret(&self) -> Result<Zeroizing<Vec<u8>>, NoSecret> {
        self.0.clone().map(|secret| Zeroizing::new(secret.to_vec()))
    }
}

/// A keyring that counts how often it is asked: asking a locked one puts
/// a prompt on the user's screen.
struct Asked(Keyring, Arc<AtomicUsize>);

impl SecretSource for Asked {
    fn secret(&self) -> Result<Zeroizing<Vec<u8>>, NoSecret> {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.secret()
    }
}

fn unlocked() -> Box<dyn SecretSource> {
    Box::new(Keyring(Ok(KEYRING_SECRET)))
}

fn server_url() -> String {
    std::env::var("BAKKIT_TEST_SERVER").expect("BAKKIT_TEST_SERVER names the development stack")
}

fn client() -> AccountClient {
    let server = ServerUrl::parse(&server_url(), LoopbackHttp::Allow).unwrap();
    let server_id = fetch_capabilities(&server)
        .unwrap()
        .server_id
        .parse()
        .unwrap();
    AccountClient::new(server, server_id)
}

/// An address nothing listens on.
fn dead_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}/", listener.local_addr().unwrap())
}

fn timing() -> Timing {
    Timing {
        quiet: 0,
        latest: 0,
        ..Timing::default()
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let mut suffix = [0u8; 8];
        OsRandom.fill(&mut suffix);
        let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = std::env::temp_dir().join(format!("bakkit-agent-{label}-{suffix}"));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A test that failed between two chmods leaves a directory that
        // cannot be removed as it is.
        let _ = std::process::Command::new("chmod")
            .args(["-R", "u+rwx"])
            .arg(&self.0)
            .status();
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One device: its state directory, its agent and the clock the agent is
/// told.
struct Station {
    scratch: Scratch,
    directory: StateDir,
    client: AccountClient,
    alias: &'static str,
    recovery: RecoverySecret,
    agent: Agent,
    now: i64,
}

impl Station {
    /// A new installation that claims the account behind `alias`.
    fn claim(alias: &'static str) -> Self {
        let scratch = Scratch::new(alias);
        let directory = StateDir::at(scratch.0.join("state"), scratch.0.join("run"));
        let client = client();
        let recovery = RecoverySecret::generate(&mut OsRandom);
        let account = client.lookup(alias).unwrap();
        assert_eq!(
            account.state,
            AccountState::Unclaimed,
            "account {alias:?} was used by an earlier run"
        );
        let url = server_url();
        claim_account(
            &directory,
            unlocked().as_ref(),
            server(&client, &url, alias),
            &account,
            &recovery,
        )
        .unwrap();
        let agent = Agent::open(directory.clone(), unlocked(), timing()).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        Self {
            scratch,
            directory,
            client,
            alias,
            recovery,
            agent,
            now,
        }
    }

    /// A new directory below the scratch directory, selected as a root.
    fn root(&mut self, name: &str) -> PathBuf {
        let path = self.scratch.0.join(name);
        fs::create_dir_all(&path).unwrap();
        self.agent.add_root(&path, self.now).unwrap();
        path
    }

    /// Lets the agent work until it has nothing to do at the current time.
    fn settle(&mut self) {
        for _ in 0..200 {
            if self.agent.run_once(self.now).unwrap() > self.now {
                return;
            }
        }
        panic!("the agent never came to rest: {:#?}", self.status());
    }

    /// Moves the agent's clock forward and lets it work.
    fn pass(&mut self, seconds: i64) {
        self.now += seconds;
        self.settle();
    }

    fn status(&self) -> Status {
        self.agent.status().unwrap()
    }

    fn issue(&self, kind: &str) -> Option<String> {
        self.status()
            .issues
            .into_iter()
            .find(|issue| issue.kind == kind)
            .map(|issue| issue.detail)
    }

    /// Ends the agent as the end of its process would: the database is
    /// closed. An agent on a directory of its own stands in until the next
    /// one is opened.
    fn shut_down(&mut self) {
        let idle = StateDir::at(self.scratch.0.join("idle"), self.scratch.0.join("idle-run"));
        self.agent = Agent::open(idle, unlocked(), timing()).unwrap();
    }

    /// Shuts the agent down and starts it again on the same state.
    fn restart(&mut self, keyring: Box<dyn SecretSource>) {
        self.shut_down();
        self.agent = Agent::open(self.directory.clone(), keyring, timing()).unwrap();
    }

    fn offline(&mut self) {
        self.agent
            .set_server_address(&dead_address(), true)
            .unwrap();
    }

    fn online(&mut self) {
        self.agent.set_server_address(&server_url(), true).unwrap();
    }

    /// The account's ID and the key that signs the owner's operations.
    fn owner(&self) -> (AccountId, Credential) {
        let recovered = recover(&self.client, self.alias, &self.recovery).unwrap();
        let (management, _) = envelope_credentials(&recovered.secrets);
        (recovered.account_id, management)
    }

    /// What a machine with nothing but the recovery words reads.
    fn catalog(&self) -> Catalog {
        self.read(|connection, repository| Catalog::load(connection, repository).unwrap())
    }

    fn read<T>(&self, work: impl FnOnce(&mut Connection<'_>, &Repository) -> T) -> T {
        let recovered = recover(&self.client, self.alias, &self.recovery).unwrap();
        let repository = Repository::new(
            recovered.account_id,
            recovered.repository_id,
            &recovered.secrets,
        );
        let (_, read) = envelope_credentials(&recovered.secrets);
        let mut connection =
            Connection::open(&self.client, recovered.account_id, &read, Scope::Read).unwrap();
        work(&mut connection, &repository)
    }

    /// The current files on the server by path, each with its size.
    fn files_on_server(&self) -> BTreeMap<String, u64> {
        self.catalog()
            .files_at(None)
            .into_iter()
            .map(|file| (file.manifest.relative_path.clone(), file.manifest.size))
            .collect()
    }
}

fn server<'a>(client: &'a AccountClient, url: &'a str, alias: &'a str) -> Server<'a> {
    Server {
        accounts: client,
        url,
        allow_loopback_http: true,
        alias,
    }
}

/// The sizes of the content versions and the number of deletions, in
/// commit order.
fn history(catalog: &Catalog) -> (Vec<u64>, usize) {
    let mut sizes = Vec::new();
    let mut deletions = 0;
    for version in catalog.versions() {
        match &version.change {
            Change::Content { manifest, .. } => sizes.push(manifest.size),
            Change::Deleted => deletions += 1,
            Change::Unreadable => panic!("version {} cannot be read", version.commit_seq),
        }
    }
    (sizes, deletions)
}

/// The files below `directory` by relative path, each with its size.
fn files_on_disk(directory: &Path) -> BTreeMap<String, u64> {
    fn walk(directory: &Path, prefix: &str, found: &mut BTreeMap<String, u64>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().to_str().unwrap());
            let metadata = entry.metadata().unwrap();
            if metadata.is_dir() {
                walk(&entry.path(), &format!("{name}/"), found);
            } else {
                found.insert(name, metadata.len());
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(directory, "", &mut found);
    found
}

/// Writes a file and gives it a time of its own, so that two saves within
/// one tick of the file system's clock are still two states.
fn write(path: &Path, content: &[u8], seconds_ago: u64) {
    fs::write(path, content).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds_ago))
        .unwrap();
}

#[test]
#[ignore = "needs the development stack"]
fn folders_with_the_same_name_are_two_roots_and_overlapping_ones_are_refused() {
    let mut station = Station::claim("agent-roots");
    let first = station.root("a/docs");
    let second = station.root("b/docs");
    fs::create_dir(first.join("sub")).unwrap();
    fs::write(first.join("note.txt"), "from a").unwrap();
    fs::write(first.join("sub/deep.txt"), "below a").unwrap();
    fs::write(second.join("note.txt"), "from b, longer").unwrap();
    station.settle();
    assert_eq!(station.status().state, AgentState::IdleProtected);
    assert_eq!(station.status().queued_paths, 0);

    let now = station.now;
    let refused = |agent: &mut Agent, path: &Path| agent.add_root(path, now).unwrap_err();
    assert!(matches!(
        refused(&mut station.agent, &first.join("sub")),
        RootError::Inside { .. }
    ));
    assert!(matches!(
        refused(&mut station.agent, &station.scratch.0.join("a")),
        RootError::Contains { .. }
    ));
    assert!(matches!(
        refused(&mut station.agent, &first),
        RootError::AlreadySelected(_)
    ));
    // The same directory by another name is the same directory.
    let link = station.scratch.0.join("link-to-docs");
    std::os::unix::fs::symlink(&first, &link).unwrap();
    assert!(matches!(
        refused(&mut station.agent, &link),
        RootError::AlreadySelected(_)
    ));
    assert!(matches!(
        refused(&mut station.agent, station.directory.path()),
        RootError::OwnDirectory(_)
    ));
    assert_eq!(station.status().roots.len(), 2);

    let target = station.scratch.0.join("restored");
    fs::create_dir(&target).unwrap();
    station.read(|connection, repository| {
        let lease = ReadLease::open(connection).ok();
        let catalog = Catalog::load(connection, repository).unwrap();
        restore_tree(connection, repository, &catalog, None, &target, lease).unwrap();
    });
    let mut restored: Vec<BTreeMap<String, u64>> = fs::read_dir(&target)
        .unwrap()
        .map(|root| files_on_disk(&root.unwrap().path()))
        .collect();
    restored.sort();
    assert_eq!(restored, {
        let mut expected = vec![files_on_disk(&first), files_on_disk(&second)];
        expected.sort();
        expected
    });

    // A folder that is no longer selected is no longer backed up, and that
    // is all: nothing of it is deleted or scheduled, whatever happens to
    // it afterwards (MUST-41, D16).
    let before = history(&station.catalog());
    station.agent.remove_root(&first).unwrap();
    fs::remove_dir_all(&first).unwrap();
    fs::write(second.join("later.txt"), "after the removal").unwrap();
    station.settle();
    station.pass(3601);
    station.pass(31);
    let (sizes, deletions) = history(&station.catalog());
    assert_eq!(deletions, 0);
    assert_eq!(sizes.len(), before.0.len() + 1);
    let pending = station.read(|connection, _| connection.lifecycle().unwrap().versions.pending);
    assert_eq!(pending, 0);
    assert_eq!(station.status().roots.len(), 1);
    assert_eq!(station.status().state, AgentState::IdleProtected);
}

#[test]
#[ignore = "needs the development stack"]
fn a_save_by_rename_is_a_new_version_and_never_a_deletion() {
    let mut station = Station::claim("agent-save");
    let root = station.root("work");
    let report = root.join("report.txt");
    fs::write(&report, "first").unwrap();
    station.settle();

    // What an editor does: the new content under another name, then the
    // name of the file.
    let temporary = root.join(".report.txt.swp");
    fs::write(&temporary, "the second").unwrap();
    fs::rename(&temporary, &report).unwrap();
    station.settle();
    station.pass(31);

    // And what another editor does: the file is gone for a moment.
    fs::remove_file(&report).unwrap();
    station.settle();
    fs::write(&report, "and now the third").unwrap();
    station.pass(31);
    station.pass(3601);

    let catalog = station.catalog();
    assert_eq!(history(&catalog), (vec![5, 10, 17], 0));
    let files: Vec<_> = catalog
        .versions()
        .iter()
        .map(|version| version.file_id)
        .collect();
    assert!(
        files.windows(2).all(|pair| pair[0] == pair[1]),
        "the three versions are versions of one file"
    );
    assert_eq!(station.status().state, AgentState::IdleProtected);
}

#[test]
#[ignore = "needs the development stack"]
fn after_the_kernel_dropped_events_a_rescan_finds_what_a_full_scan_finds() {
    let mut station = Station::claim("agent-overflow");
    let root = station.root("busy");
    for name in ["first.log", "second.log", "doomed.txt"] {
        fs::write(root.join(name), name).unwrap();
    }
    fs::create_dir(root.join("deep")).unwrap();
    fs::write(root.join("deep/kept.txt"), "kept").unwrap();
    station.settle();
    assert_eq!(station.files_on_server(), files_on_disk(&root));

    // More events than the kernel keeps for one reader, with the changes
    // that matter in the middle of them. Two files in turn: the kernel
    // merges an event that repeats the one before it.
    let queue: usize = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        queue < 1_000_000,
        "this test writes one event per queue slot"
    );
    let storm = |count: usize| {
        for round in 0..count {
            let name = if round % 2 == 0 {
                "first.log"
            } else {
                "second.log"
            };
            fs::OpenOptions::new()
                .append(true)
                .open(root.join(name))
                .unwrap()
                .set_len(round as u64 % 7)
                .unwrap();
        }
    };
    storm(queue);
    fs::remove_file(root.join("doomed.txt")).unwrap();
    fs::create_dir(root.join("late")).unwrap();
    for number in 0..20 {
        fs::write(root.join(format!("late/{number}.txt")), vec![b'x'; number]).unwrap();
    }
    fs::write(root.join("deep/kept.txt"), "kept and changed").unwrap();
    storm(queue / 4);

    station.settle();
    station.pass(31);
    assert_eq!(station.files_on_server(), files_on_disk(&root));
    assert_eq!(history(&station.catalog()).1, 1, "one file was deleted");
    assert_eq!(station.status().state, AgentState::IdleProtected);
}

#[test]
#[ignore = "needs the development stack"]
fn a_folder_that_went_away_records_no_deletion_until_the_user_says_so() {
    let mut station = Station::claim("agent-mount");
    let root = station.root("drive");
    fs::create_dir(root.join("photos")).unwrap();
    for name in ["a.txt", "b.txt", "photos/c.jpg"] {
        fs::write(root.join(name), name).unwrap();
    }
    station.settle();
    assert_eq!(history(&station.catalog()), (vec![5, 5, 12], 0));
    let nothing_deleted = |station: &Station| assert_eq!(history(&station.catalog()).1, 0);

    // The drive is not mounted: its place is an empty directory.
    let elsewhere = station.scratch.0.join("unmounted");
    fs::rename(&root, &elsewhere).unwrap();
    fs::create_dir(&root).unwrap();
    station.settle();
    station.pass(31);
    station.pass(3601);
    nothing_deleted(&station);
    assert!(station.status().roots[0].unavailable.is_some());
    assert!(
        station
            .issue("root-unavailable")
            .unwrap()
            .contains("3 files")
    );

    // Its place is not there at all.
    fs::remove_dir(&root).unwrap();
    station.pass(3601);
    station.pass(31);
    nothing_deleted(&station);
    assert!(station.issue("root-unavailable").is_some());

    // It is back, and one directory in it cannot be read.
    fs::rename(&elsewhere, &root).unwrap();
    fs::set_permissions(root.join("photos"), Permissions::from_mode(0o000)).unwrap();
    station.pass(3601);
    station.pass(31);
    nothing_deleted(&station);
    assert_eq!(station.issue("root-unavailable"), None);
    assert!(station.issue("unreadable").unwrap().contains("photos"));
    fs::set_permissions(root.join("photos"), Permissions::from_mode(0o755)).unwrap();
    station.pass(3601);
    assert_eq!(station.issue("unreadable"), None);

    // A file the user deletes is recorded as deleted, after the grace.
    fs::remove_file(root.join("a.txt")).unwrap();
    station.settle();
    nothing_deleted(&station);
    station.pass(31);
    assert_eq!(history(&station.catalog()).1, 1);

    // The user deletes everything. That looks like a drive that is gone,
    // until the user says that it is not.
    fs::remove_dir_all(root.join("photos")).unwrap();
    fs::remove_file(root.join("b.txt")).unwrap();
    station.settle();
    station.pass(31);
    station.pass(3601);
    assert_eq!(history(&station.catalog()).1, 1);
    assert!(station.status().roots[0].unavailable.is_some());
    station
        .agent
        .confirm_empty_root(&root, station.now)
        .unwrap();
    station.settle();
    station.pass(31);
    assert_eq!(history(&station.catalog()), (vec![5, 5, 12], 3));
    assert_eq!(station.files_on_server(), BTreeMap::new());
    assert_eq!(station.status().roots[0].unavailable, None);
    assert_eq!(station.status().state, AgentState::IdleProtected);
}

#[test]
#[ignore = "needs the development stack"]
fn offline_changes_wait_in_a_bounded_spool_and_what_did_not_fit_is_said() {
    let mut station = Station::claim("agent-offline");
    let root = station.root("notes");
    write(&root.join("a.txt"), b"1", 50);
    fs::write(root.join("old.txt"), "to be deleted").unwrap();
    station.settle();
    assert_eq!(history(&station.catalog()), (vec![1, 13], 0));
    station.agent.set_spool_budget(64 * 1024).unwrap();

    station.offline();
    write(&root.join("a.txt"), b"22", 40);
    station.settle();
    assert_eq!(station.status().state, AgentState::Offline);
    assert!(station.status().detail.is_some());
    assert_eq!(station.status().spooled_versions, 1);
    write(&root.join("a.txt"), b"333", 30);
    station.settle();
    assert_eq!(station.status().spooled_versions, 2);

    // Larger than the spool's budget: two states of it are never captured.
    let mut large = vec![0; 200 * 1024];
    OsRandom.fill(&mut large);
    write(&root.join("big.bin"), &large, 20);
    station.settle();
    OsRandom.fill(&mut large);
    write(&root.join("big.bin"), &large, 10);
    station.pass(61);
    station.pass(61);
    assert_eq!(station.status().spooled_versions, 2);
    assert!(station.status().spool_bytes <= 64 * 1024);

    fs::remove_file(root.join("old.txt")).unwrap();
    station.settle();
    station.pass(31);
    assert_eq!(station.status().spooled_versions, 3);
    // Nothing reached the server, and nothing in the spool is readable.
    assert_eq!(history(&station.catalog()), (vec![1, 13], 0));
    for entry in fs::read_dir(station.directory.path().join("spool")).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(3).any(|window| window == b"333"));
    }

    // The machine is switched off and on again while offline.
    station.restart(unlocked());
    station.offline();
    station.settle();
    assert_eq!(station.status().spooled_versions, 3);
    assert_eq!(station.status().state, AgentState::Offline);

    OsRandom.fill(&mut large);
    write(&root.join("big.bin"), &large[..150 * 1024], 5);
    station.online();
    station.pass(61);
    station.pass(61);
    // In the order it happened: the two captured states of a.txt, the
    // deletion, and big.bin as it is now.
    assert_eq!(
        history(&station.catalog()),
        (vec![1, 13, 2, 3, 150 * 1024], 1)
    );
    let status = station.status();
    assert_eq!(status.state, AgentState::IdleProtected, "{status:#?}");
    assert_eq!((status.spooled_versions, status.spool_bytes), (0, 0));
    assert_eq!(
        fs::read_dir(station.directory.path().join("spool"))
            .unwrap()
            .count(),
        0
    );
    let missed = station.issue("missed-versions").unwrap();
    assert!(
        missed.starts_with("2 changes to 1 file were not captured"),
        "{missed}"
    );
}

/// The server behind an address that can go away and come back, as a
/// network does: a forwarder on a port of this machine.
struct Network {
    address: std::net::SocketAddr,
    up: Option<(Arc<AtomicBool>, thread::JoinHandle<()>)>,
}

impl Network {
    fn down() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        Self {
            address: listener.local_addr().unwrap(),
            up: None,
        }
    }

    fn url(&self) -> String {
        format!("http://{}/", self.address)
    }

    fn come_up(&mut self) {
        let server = server_url();
        let target = server
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_owned();
        let listener = TcpListener::bind(self.address).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let forwarder = thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                let Ok((client, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                client.set_nonblocking(false).unwrap();
                let Ok(server) = std::net::TcpStream::connect(&target) else {
                    continue;
                };
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), server.try_clone().unwrap()),
                    (server, client),
                ] {
                    thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(std::net::Shutdown::Write);
                    });
                }
            }
        });
        self.up = Some((stop, forwarder));
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        if let Some((stop, forwarder)) = self.up.take() {
            stop.store(true, Ordering::SeqCst);
            let _ = forwarder.join();
        }
    }
}

#[test]
#[ignore = "needs the development stack"]
fn a_night_asleep_ends_with_everything_sent_and_nothing_recorded_as_deleted() {
    let mut station = Station::claim("agent-sleep");
    let root = station.root("notes");
    let drive = station.root("drive");
    write(&root.join("a.txt"), b"before", 50);
    write(&root.join("b.txt"), b"kept", 50);
    write(&drive.join("c.txt"), b"on the drive", 50);
    station.settle();

    let mut network = Network::down();
    station
        .agent
        .set_server_address(&network.url(), true)
        .unwrap();
    write(&root.join("a.txt"), b"while away", 40);
    station.settle();
    assert_eq!(station.status().state, AgentState::Offline);
    assert_eq!(station.status().spooled_versions, 1);

    // The evening: a file is taken away by something that puts it back
    // in the morning, the drive is unplugged, the lid is closed.
    let unplugged = station.scratch.0.join("unplugged");
    fs::remove_file(root.join("b.txt")).unwrap();
    fs::rename(&drive, &unplugged).unwrap();
    station.settle();

    // The morning, eight hours later: every pause the agent was in has
    // long ended, the deletion grace among them. What counts is what is
    // there when it looks.
    network.come_up();
    write(&root.join("b.txt"), b"kept", 1);
    fs::rename(&unplugged, &drive).unwrap();
    station.pass(8 * 3600);
    station.pass(31);

    let (mut sizes, deletions) = history(&station.catalog());
    sizes.sort_unstable();
    assert_eq!((sizes, deletions), (vec![4, 6, 10, 12], 0));
    let status = station.status();
    assert_eq!(status.state, AgentState::IdleProtected, "{status:#?}");
    assert_eq!(status.spooled_versions, 0);
    assert!(station.issue("root-unavailable").is_none());
}

#[test]
#[ignore = "needs the development stack"]
fn a_pending_closure_stops_writes_and_a_cancelled_one_needs_the_device_enrolled_again() {
    let mut station = Station::claim("agent-closure");
    let root = station.root("home");
    fs::write(root.join("before.txt"), "before").unwrap();
    station.settle();
    let (account_id, management) = station.owner();

    // The closure begins while no agent runs. The next one learns of it
    // when it asks for a session, and captures nothing for an account
    // that takes no writes.
    station.shut_down();
    station
        .client
        .schedule_closure(account_id, &management, 30)
        .unwrap();
    fs::write(root.join("during.txt"), "during the closure").unwrap();
    station.agent = Agent::open(station.directory.clone(), unlocked(), timing()).unwrap();
    station.settle();
    station.pass(901);
    assert_eq!(station.status().state, AgentState::ClosurePending);
    assert_eq!(history(&station.catalog()), (vec![6], 0));
    assert_eq!(station.status().spooled_versions, 0);

    // Started again, it remembers, and it still finds out when that ends.
    station.restart(unlocked());
    station.settle();
    assert_eq!(station.status().state, AgentState::ClosurePending);
    station
        .client
        .cancel_closure(account_id, &management)
        .unwrap();
    station.pass(901);
    let status = station.status();
    assert_eq!(status.state, AgentState::AccessRevoked);
    assert!(status.detail.unwrap().contains("recovery words"));
    assert_eq!(history(&station.catalog()), (vec![6], 0));

    // The words bring the device back; what waited is backed up.
    let url = server_url();
    station.shut_down();
    enroll_device(
        &station.directory,
        unlocked().as_ref(),
        server(&station.client, &url, station.alias),
        &station.recovery,
    )
    .unwrap();
    station.agent = Agent::open(station.directory.clone(), unlocked(), timing()).unwrap();
    station.settle();
    assert_eq!(history(&station.catalog()), (vec![6, 18], 0));
    assert_eq!(station.status().state, AgentState::IdleProtected);

    // And a closure that begins while the agent runs: the commit it tries
    // is refused, and that is how it learns.
    station
        .client
        .schedule_closure(account_id, &management, 30)
        .unwrap();
    fs::write(root.join("later.txt"), "later").unwrap();
    station.settle();
    assert_eq!(station.status().state, AgentState::ClosurePending);
    assert_eq!(station.status().spooled_versions, 0);
    assert_eq!(history(&station.catalog()), (vec![6, 18], 0));
}

#[test]
#[ignore = "needs the development stack"]
fn without_the_keyring_the_agent_is_locked_and_no_key_is_anywhere_else() {
    let scratch = Scratch::new("agent-keyring");
    let directory = StateDir::at(scratch.0.join("state"), scratch.0.join("run"));
    let client = client();
    let url = server_url();
    let recovery = RecoverySecret::generate(&mut OsRandom);
    let account = client.lookup("agent-keyring").unwrap();
    assert_eq!(account.state, AccountState::Unclaimed);

    // Setup refuses before anything is sent.
    for keyring in [
        Keyring(Err(NoSecret::Locked)),
        Keyring(Err(NoSecret::Unavailable("no portal".into()))),
    ] {
        let refused = claim_account(
            &directory,
            &keyring,
            server(&client, &url, "agent-keyring"),
            &account,
            &recovery,
        )
        .unwrap_err();
        assert!(matches!(refused, SetupError::Keys(_)), "{refused}");
        assert!(refused.to_string().starts_with("nothing was set up"));
    }
    assert_eq!(
        client.lookup("agent-keyring").unwrap().state,
        AccountState::Unclaimed
    );
    assert!(!directory.path().join("vault").exists());

    claim_account(
        &directory,
        unlocked().as_ref(),
        server(&client, &url, "agent-keyring"),
        &account,
        &recovery,
    )
    .unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let work = scratch.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("secret-plan.txt"), "the plan").unwrap();

    let recovered = recover(&client, "agent-keyring", &recovery).unwrap();
    let versions_on_server = || {
        let (_, read) = envelope_credentials(&recovered.secrets);
        Connection::open(&client, recovered.account_id, &read, Scope::Read)
            .unwrap()
            .all_versions()
            .unwrap()
            .len()
    };
    for keyring in [
        Keyring(Err(NoSecret::Locked)),
        Keyring(Err(NoSecret::Unavailable("no portal".into()))),
        Keyring(Ok(b"the secret of another application")),
    ] {
        let mut agent = Agent::open(directory.clone(), Box::new(keyring), timing()).unwrap();
        let _ = agent.add_root(&work, now);
        for round in 0..5 {
            agent.run_once(now + round * 60).unwrap();
        }
        let status = agent.status().unwrap();
        assert_eq!(status.state, AgentState::Locked);
        assert!(status.detail.is_some());
        assert_eq!(versions_on_server(), 0);
    }

    // A locked keyring is asked once and then left alone for a quarter of
    // an hour, unless the user asks; a session without one is asked again
    // soon, since nobody sees that.
    for (keyring, after_five_minutes) in [
        (Keyring(Err(NoSecret::Locked)), 1),
        (Keyring(Err(NoSecret::Unavailable("no portal".into()))), 5),
    ] {
        let asked = Arc::new(AtomicUsize::new(0));
        let keyring = Box::new(Asked(keyring, Arc::clone(&asked)));
        let mut agent = Agent::open(directory.clone(), keyring, timing()).unwrap();
        for round in 0..5 {
            agent.run_once(now + round * 60).unwrap();
        }
        assert_eq!(asked.load(Ordering::SeqCst), after_five_minutes);
        agent.request_rescan().unwrap();
        agent.run_once(now + 300).unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), after_five_minutes + 1);
    }

    // The key the device signs with is in the vault and nowhere in the
    // clear: not in a file beside it, not in the database.
    let binding = VaultBinding {
        account_id: recovered.account_id,
        repository_id: recovered.repository_id,
    };
    let vault = fs::read(directory.path().join("vault")).unwrap();
    let keys = open_vault(KEYRING_SECRET, &binding, &vault).unwrap();
    let mut files = 0;
    let mut pending = vec![scratch.0.clone()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            files += 1;
            let bytes = fs::read(&path).unwrap();
            for secret in [
                keys.device_seed().as_slice(),
                recovered.secrets.management_auth_seed(),
                recovered.secrets.read_auth_seed(),
            ] {
                assert!(
                    !bytes.windows(32).any(|window| window == secret),
                    "{} holds a key in the clear",
                    path.display()
                );
            }
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(recovery.words()[0..3].join(" ").as_str()));
        }
    }
    assert!(
        files >= 3,
        "the scan saw the vault, the database and the file"
    );

    let mut agent = Agent::open(directory, unlocked(), timing()).unwrap();
    for round in 0..5 {
        agent.run_once(now + 600 + round).unwrap();
    }
    assert_eq!(agent.status().unwrap().state, AgentState::IdleProtected);
    assert_eq!(versions_on_server(), 1);
}

#[test]
#[ignore = "needs the development stack"]
fn a_version_the_owner_removes_is_backed_up_again_while_the_file_exists() {
    let mut station = Station::claim("agent-removal");
    let root = station.root("docs");
    fs::write(root.join("kept.txt"), "still here").unwrap();
    fs::write(root.join("other.txt"), "other").unwrap();
    station.settle();
    let catalog = station.catalog();
    let version = catalog
        .files_at(None)
        .into_iter()
        .find(|file| file.manifest.relative_path == "kept.txt")
        .unwrap()
        .version
        .clone();

    let (account_id, management) = station.owner();
    station
        .client
        .schedule_removal(account_id, &management, version.version_id)
        .unwrap();
    station.pass(901);

    let catalog = station.catalog();
    let of_file: Vec<_> = catalog
        .versions()
        .iter()
        .filter(|other| other.file_id == version.file_id)
        .map(|other| other.state)
        .collect();
    assert_eq!(of_file, [VersionState::Pending, VersionState::Retained]);
    assert_eq!(
        catalog.versions().len(),
        3,
        "the other file was not sent again"
    );
    let status = station.status();
    assert_eq!(status.pending_versions, 1);
    assert!(status.next_removal_at.is_some());
    assert!(
        station
            .issue("versions-leaving")
            .unwrap()
            .starts_with("1 version is")
    );
    assert_eq!(status.state, AgentState::IdleProtected);
}

#[test]
#[ignore = "needs the development stack"]
fn a_full_account_blocks_new_versions_and_takes_nothing_away() {
    let mut station = Station::claim("agent-quota");
    let root = station.root("media");
    fs::write(root.join("a-small.txt"), "small").unwrap();
    station.settle();
    assert_eq!(history(&station.catalog()), (vec![5], 0));

    let mut large = vec![0; 6 * 1024 * 1024];
    OsRandom.fill(&mut large);
    fs::write(root.join("large.bin"), &large).unwrap();
    station.settle();
    let status = station.status();
    assert_eq!(status.state, AgentState::QuotaBlocked, "{status:#?}");
    assert!(
        station
            .issue("quota")
            .unwrap()
            .contains("nothing old is removed")
    );
    assert_eq!(history(&station.catalog()), (vec![5], 0));

    fs::remove_file(root.join("large.bin")).unwrap();
    fs::write(root.join("b-small.txt"), "fits").unwrap();
    station.pass(601);
    station.pass(31);
    assert_eq!(history(&station.catalog()), (vec![5, 4], 0));
    assert_eq!(station.issue("quota"), None);
    assert_eq!(station.status().state, AgentState::IdleProtected);
}

#[test]
#[ignore = "needs the development stack"]
fn a_captured_version_that_was_damaged_on_the_device_is_not_sent() {
    let mut station = Station::claim("agent-spool");
    let root = station.root("notes");
    station.settle();
    station.offline();
    write(&root.join("a.txt"), b"captured and then damaged", 30);
    station.settle();
    assert_eq!(station.status().spooled_versions, 1);

    // One bit of its manifest, as a failing disk would do it.
    let spool = station.directory.path().join("spool");
    let manifest = fs::read_dir(&spool)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("2-")
        })
        .unwrap();
    let mut bytes = fs::read(&manifest).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x01;
    fs::write(&manifest, bytes).unwrap();

    write(&root.join("a.txt"), b"what it is now", 5);
    station.online();
    station.settle();
    // The damaged version does not exist on the server; the file does, as
    // it is now.
    assert_eq!(history(&station.catalog()), (vec![14], 0));
    assert!(station.issue("spool-damaged").is_some());
    assert!(
        station
            .issue("missed-versions")
            .unwrap()
            .starts_with("1 change to 1 file was")
    );
    assert_eq!(fs::read_dir(&spool).unwrap().count(), 0);
    assert_eq!(station.status().state, AgentState::IdleProtected);
}

/// Threat model, section 5: a server put back from a copy of itself is
/// told, and what it lost is backed up again.
#[test]
#[ignore = "needs the development stack"]
fn a_server_that_went_back_is_told_and_what_it_lost_is_backed_up_again() {
    let mut station = Station::claim("agent-rollback");
    let root = station.root("notes");
    write(&root.join("kept.txt"), b"kept", 30);
    write(&root.join("lost.txt"), b"lost", 30);
    station.settle();
    let commits_of = |station: &Station, path: &str| -> Vec<u64> {
        station
            .catalog()
            .versions()
            .iter()
            .filter(|version| {
                matches!(&version.change, Change::Content { manifest, .. }
                    if manifest.relative_path == path)
            })
            .map(|version| version.commit_seq)
            .collect()
    };
    let kept = commits_of(&station, "kept.txt");
    let lost = commits_of(&station, "lost.txt");
    assert_eq!((kept.len(), lost.len()), (1, 1));

    // What the device sees of a server put back from a copy: it made a
    // version of lost.txt and read events the server does not have.
    station.shut_down();
    let ahead = (kept[0].max(lost[0]) + 5) as i64;
    let database = rusqlite::Connection::open(station.directory.path().join("agent.db")).unwrap();
    database
        .execute(
            "UPDATE files SET commit_seq = ?1 WHERE relative_path = 'lost.txt'",
            [ahead],
        )
        .unwrap();
    for (key, value) in [("last_commit_seq", ahead), ("last_event_id", 1_000_000)] {
        database
            .execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                (key, value.to_string()),
            )
            .unwrap();
    }
    drop(database);
    station.restart(unlocked());
    station.settle();

    let told = station.issue("server-went-back").unwrap();
    assert!(
        told.starts_with("the server's record ends at commit ")
            && told.ends_with("; 1 file is backed up again"),
        "{told}"
    );
    assert_eq!(commits_of(&station, "kept.txt"), kept);
    let again = commits_of(&station, "lost.txt");
    assert_eq!(again.len(), 2, "lost.txt is backed up again");
    assert_eq!(station.status().last_commit_seq, again.last().copied());
    assert_eq!(station.status().state, AgentState::IdleProtected);

    // Told once: the next look at the server finds it level with the device.
    station.agent.dismiss("server-went-back").unwrap();
    station.pass(timing().lifecycle_every + 1);
    assert_eq!(station.issue("server-went-back"), None);
}

/// The agent as the window has it: on a thread of its own, in real time.
#[test]
#[ignore = "needs the development stack"]
fn a_request_ends_the_reading_of_a_large_file_and_the_state_is_seen_meanwhile() {
    const SIZE: usize = 96 << 20;
    let mut station = Station::claim("agent-service");
    let root = station.root("films");
    // Nothing in it repeats or compresses: all of it has to be sent.
    let mut content = File::create(root.join("film.bin")).unwrap();
    let mut piece = vec![0u8; 1 << 20];
    for _ in 0..SIZE >> 20 {
        OsRandom.fill(&mut piece);
        std::io::Write::write_all(&mut content, &piece).unwrap();
    }
    drop(content);
    station.shut_down();

    let service = Service::start(station.directory.clone(), unlocked(), timing()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let seen = loop {
        match service.status().working_on {
            Some(seen) if seen.read > 0 => break seen,
            _ => assert!(Instant::now() < deadline, "the file was never read"),
        }
        thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(seen.path, root.join("film.bin").to_str().unwrap());
    assert_eq!(seen.size, SIZE as u64);
    assert!(
        seen.read < seen.size,
        "the file was read before anyone looked"
    );

    let asked = Instant::now();
    assert!(service.request(Request::Pause).ok);
    assert!(
        asked.elapsed() < Duration::from_secs(10),
        "pausing waited for the upload"
    );
    let paused = service.status();
    assert_eq!(paused.state, AgentState::Paused);
    assert_eq!(paused.working_on, None);
    // Interrupted is not failed: the file waits, and nothing is reported.
    assert_eq!(paused.queued_paths, 1);
    assert_eq!(paused.issues, Vec::new());
    assert!(station.files_on_server().is_empty());

    fs::write(root.join("film.bin"), b"a short film").unwrap();
    assert!(service.request(Request::Resume).ok);
    let deadline = Instant::now() + Duration::from_secs(60);
    while service.status().state != AgentState::IdleProtected
        || service.status().roots[0].files != 1
    {
        assert!(
            Instant::now() < deadline,
            "never backed up: {:#?}",
            service.status()
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        station.files_on_server(),
        BTreeMap::from([("film.bin".to_owned(), 12)])
    );
    service.stop().unwrap();
}
