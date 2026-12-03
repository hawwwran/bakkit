// SPDX-License-Identifier: AGPL-3.0-or-later
//! Backup and restore against a running Bakkit server: real HTTP, real PHP,
//! real SQL and files. Ignored by default because they need the development
//! stack; `scripts/verify` runs them with `BAKKIT_TEST_SERVER` set. Every
//! test claims its own account (dev/config.dev.php lists them), so a stack
//! serves one run.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};

use bakkit_agent::{
    AccountClient, BackupReport, BackupTreeError, Catalog, Change, Connection, EmptyRoot,
    FetchError, LoopbackHttp, PendingClaim, RepositoryIdentity, RestoreReport, ServerUrl,
    UploadError, back_up_directory, envelope_credentials, fetch_capabilities, recover,
    restore_tree,
};
use bakkit_core::{BackupError, OsRandom, RandomSource, RecoverySecret, Repository, RootId};
use bakkit_protocol::{AccountState, Credential, Scope};

const MIB: usize = 1024 * 1024;

fn server() -> ServerUrl {
    let url = std::env::var("BAKKIT_TEST_SERVER")
        .expect("BAKKIT_TEST_SERVER names the development stack");
    ServerUrl::parse(&url, LoopbackHttp::Allow).unwrap()
}

fn client_of(server: ServerUrl) -> AccountClient {
    let server_id = fetch_capabilities(&server)
        .unwrap()
        .server_id
        .parse()
        .unwrap();
    AccountClient::new(server, server_id)
}

/// Claims the unclaimed account behind `alias` the way a new installation does.
fn claim(client: &AccountClient, alias: &str) -> (RecoverySecret, PendingClaim) {
    let account = client.lookup(alias).unwrap();
    assert_eq!(
        account.state,
        AccountState::Unclaimed,
        "account {alias:?} was used by an earlier run"
    );
    let recovery = RecoverySecret::generate(&mut OsRandom);
    let pending = PendingClaim::prepare(&account, &recovery, &mut OsRandom).unwrap();
    client.submit_claim(&pending).unwrap();
    (recovery, pending)
}

/// The device that claimed the account: its key and the repository it opens.
struct Device {
    credential: Credential,
    repository: Repository,
    identity: RepositoryIdentity,
}

impl Device {
    fn of(pending: &PendingClaim) -> Self {
        Self {
            credential: pending.device(),
            repository: Repository::new(
                pending.account_id,
                pending.repository_id,
                &pending.secrets,
            ),
            identity: RepositoryIdentity {
                repository_id: pending.repository_id,
                epoch: pending.epoch,
            },
        }
    }

    fn connect<'a>(&'a self, client: &'a AccountClient, pending: &PendingClaim) -> Connection<'a> {
        Connection::open(client, pending.account_id, &self.credential, Scope::Backup).unwrap()
    }

    fn back_up(
        &self,
        client: &AccountClient,
        pending: &PendingClaim,
        root_id: RootId,
        directory: &Path,
    ) -> Result<BackupReport, BackupTreeError> {
        self.back_up_over(&mut self.connect(client, pending), root_id, directory)
    }

    fn back_up_over(
        &self,
        connection: &mut Connection<'_>,
        root_id: RootId,
        directory: &Path,
    ) -> Result<BackupReport, BackupTreeError> {
        back_up_directory(
            connection,
            &self.repository,
            self.identity,
            root_id,
            directory,
            EmptyRoot::KeepFiles,
        )
    }
}

/// What a machine that has nothing but the server's address, the alias and
/// the recovery words can do: read the catalog and restore.
fn restore_on_a_clean_client(
    client: &AccountClient,
    alias: &str,
    words: &str,
    as_of: Option<u64>,
    directory: &Path,
) -> (Catalog, RestoreReport) {
    let recovered = recover(client, alias, &RecoverySecret::parse(words).unwrap()).unwrap();
    let repository = Repository::new(
        recovered.account_id,
        recovered.repository_id,
        &recovered.secrets,
    );
    let (_, read) = envelope_credentials(&recovered.secrets);
    let mut connection =
        Connection::open(client, recovered.account_id, &read, Scope::Read).unwrap();
    let catalog = Catalog::load(&mut connection, &repository).unwrap();
    let report = restore_tree(&mut connection, &repository, &catalog, as_of, directory).unwrap();
    (catalog, report)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bakkit-live-{label}-{}", hex(&random(8))));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, relative: &str, content: &[u8]) -> PathBuf {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn random(length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];
    OsRandom.fill(&mut bytes);
    bytes
}

fn random_root() -> RootId {
    let mut id = [0; 16];
    OsRandom.fill(&mut id);
    RootId::from_bytes(id)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Debug, PartialEq, Eq)]
enum Entry {
    File {
        content: Vec<u8>,
        mode: u32,
        mtime_ns: i64,
    },
    Symlink(PathBuf),
}

/// Every file and link below `directory` by relative path. Directories are
/// not entries: format v1 records files, and a directory exists as far as a
/// file needs it.
fn tree(directory: &Path) -> BTreeMap<String, Entry> {
    fn walk(directory: &Path, prefix: &str, found: &mut BTreeMap<String, Entry>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let relative = format!("{prefix}{}", entry.file_name().to_str().unwrap());
            let metadata = fs::symlink_metadata(entry.path()).unwrap();
            if metadata.is_dir() {
                walk(&entry.path(), &format!("{relative}/"), found);
            } else if metadata.is_symlink() {
                let target = fs::read_link(entry.path()).unwrap();
                found.insert(relative, Entry::Symlink(target));
            } else {
                let file = Entry::File {
                    content: fs::read(entry.path()).unwrap(),
                    mode: metadata.permissions().mode() & 0o7777,
                    mtime_ns: metadata.mtime() * 1_000_000_000 + metadata.mtime_nsec(),
                };
                found.insert(relative, file);
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(directory, "", &mut found);
    found
}

fn quota_refusal(error: &BackupTreeError) -> Option<(u64, u64)> {
    let server = match error {
        BackupTreeError::Upload(UploadError::Server(error))
        | BackupTreeError::File {
            error: BackupError::Store(UploadError::Server(error)),
            ..
        } => error,
        _ => return None,
    };
    match server {
        FetchError::QuotaExceeded {
            required_bytes,
            available_bytes,
        } => Some((*required_bytes, *available_bytes)),
        _ => None,
    }
}

/// C08, with the deduplication and rewritten-file behaviour M3 asks for: a
/// device backs a tree up four times, and a client that has only the
/// address, the alias and the words restores the tree as it is and as it was.
#[test]
#[ignore = "needs the development stack"]
fn a_clean_client_restores_the_tree_and_its_history() {
    let client = client_of(server());
    let (recovery, pending) = claim(&client, "backup");
    let device = Device::of(&pending);
    let root_id = random_root();
    let words = recovery.words().join(" ");

    let source = Scratch::new("source");
    source.write("notes.txt", b"first thoughts\n");
    source.write("empty", b"");
    let report_path = source.write("docs/deep/er/report.bin", &random(12 * MIB));
    let vault = source.write("vault.kdbx", &random(MIB));
    let key = source.write("private/key.pem", b"dummy key material\n");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    source.write("docs/old.txt", b"to be deleted\n");
    std::os::unix::fs::symlink("notes.txt", source.0.join("link")).unwrap();

    let first = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!(
        (
            first.files_backed_up,
            first.files_unchanged,
            first.files_deleted
        ),
        (7, 0, 0)
    );
    assert!(first.skipped.is_empty(), "{:?}", first.skipped);
    assert_eq!(first.bytes_read, 13 * MIB as u64 + 15 + 19 + 14);
    let first_commit = first.last_commit_seq.unwrap();
    let as_it_was = tree(&source.0);

    let again = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!((again.files_backed_up, again.files_unchanged), (0, 7));
    assert_eq!(again.upload.objects_sent, 0);
    assert_eq!(again.last_commit_seq, None, "nothing changed, no commit");

    // A few bytes in the middle of a large file: one chunk changes.
    let mut large = OpenOptions::new().write(true).open(&report_path).unwrap();
    large.seek(SeekFrom::Start(6 * MIB as u64)).unwrap();
    large.write_all(b"sixteen new bytes").unwrap();
    large.sync_all().unwrap();
    drop(large);
    // A password database is written anew as a whole on every save.
    fs::write(&vault, random(MIB)).unwrap();
    fs::remove_file(source.0.join("docs/old.txt")).unwrap();
    source.write("docs/new.txt", b"added later\n");
    fs::set_permissions(
        source.0.join("notes.txt"),
        fs::Permissions::from_mode(0o640),
    )
    .unwrap();

    let second = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!(
        (
            second.files_backed_up,
            second.files_unchanged,
            second.files_deleted
        ),
        (4, 3, 1)
    );
    assert!(
        second.upload.bytes_sent >= MIB as u64,
        "a rewritten file travels whole"
    );
    // The rewritten megabyte and at most one chunk of the large file.
    assert!(
        second.upload.bytes_sent < 6 * MIB as u64,
        "sent {} bytes for a change of 17 bytes in 12 MiB",
        second.upload.bytes_sent
    );
    assert!(second.upload.bytes_already_stored > 7 * MIB as u64);

    // A run that finds nothing but a deletion has no object to send and
    // still commits what it found.
    fs::remove_file(source.0.join("docs/new.txt")).unwrap();
    let third = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!((third.files_backed_up, third.files_deleted), (0, 1));
    assert_eq!(third.upload.objects_sent, 0);
    assert!(third.last_commit_seq > second.last_commit_seq);
    let as_it_is = tree(&source.0);
    assert_ne!(as_it_is, as_it_was);

    // The device and everything it knew are gone from here on.
    drop((device, pending, recovery));
    let fresh = client_of(server());
    let now = Scratch::new("restored-now");
    let (catalog, report) = restore_on_a_clean_client(&fresh, "backup", &words, None, &now.0);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.reference_mismatches.is_empty());
    assert_eq!(report.files_restored, 6);
    assert_eq!(tree(&now.0.join(root_id.to_string())), as_it_is);
    assert_eq!(
        fs::read_dir(&now.0).unwrap().count(),
        1,
        "one directory per root"
    );

    let then = Scratch::new("restored-then");
    let (_, report) =
        restore_on_a_clean_client(&fresh, "backup", &words, Some(first_commit), &then.0);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.reference_mismatches.is_empty());
    assert_eq!(tree(&then.0.join(root_id.to_string())), as_it_was);

    // All of the history: seven first versions, four new ones, two deletions.
    assert_eq!(catalog.versions().len(), 13);
    let deletions = catalog
        .versions()
        .iter()
        .filter(|version| version.change == Change::Deleted)
        .count();
    assert_eq!(deletions, 2);
    let vault_versions = catalog
        .versions()
        .iter()
        .filter(|version| {
            matches!(&version.change, Change::Content { manifest, .. }
                if manifest.relative_path == "vault.kdbx")
        })
        .count();
    assert_eq!(vault_versions, 2);
    let numbers: Vec<u64> = catalog
        .versions()
        .iter()
        .map(|version| version.commit_seq)
        .collect();
    assert!(numbers.is_sorted_by(|a, b| a < b), "{numbers:?}");
}

/// Q01 and Q02 over HTTP. The account's quota in dev/config.dev.php is 4 MiB.
#[test]
#[ignore = "needs the development stack"]
fn a_full_quota_refuses_new_data_and_nothing_else() {
    const QUOTA: u64 = 4 * MIB as u64;
    let client = client_of(server());
    let (recovery, pending) = claim(&client, "quota");
    let device = Device::of(&pending);
    let words = recovery.words().join(" ");
    let usage = || device.connect(&client, &pending).usage().unwrap();
    let charged =
        |report: &BackupReport| report.upload.bytes_sent + 256 * report.upload.objects_sent;

    let source = Scratch::new("quota");
    let kept = random(MIB);
    source.write("kept.bin", &kept);
    let root_id = random_root();
    let first = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    let before = usage();
    assert_eq!(before.quota_bytes, QUOTA);
    assert_eq!(before.stored_bytes, charged(&first));
    assert_eq!(before.reserved_bytes, 0);

    // More than what is left: refused as a whole, with the numbers.
    source.write("too-large.bin", &random(4 * MIB));
    let error = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap_err();
    let (required, available) =
        quota_refusal(&error).unwrap_or_else(|| panic!("expected a quota refusal, got {error:?}"));
    assert_eq!(available, QUOTA - before.stored_bytes);
    assert!(required > available && required > 4 * MIB as u64);
    assert_eq!(
        usage(),
        before,
        "a refused plan reserves and stores nothing"
    );

    // Reading is not what a full quota refuses.
    let restored = Scratch::new("quota-restored");
    let (catalog, report) = restore_on_a_clean_client(&client, "quota", &words, None, &restored.0);
    assert_eq!(catalog.versions().len(), 1, "no half-made version");
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(
        fs::read(restored.0.join(root_id.to_string()).join("kept.bin")).unwrap(),
        kept
    );

    // Twenty backups at once, 300 KiB each, into the 3 MiB that are left.
    let sources: Vec<Scratch> = (0..20)
        .map(|number| {
            let source = Scratch::new("quota-race");
            source.write(&format!("part-{number}.bin"), &random(300 * 1024));
            source
        })
        .collect();
    // Sessions are opened one after another: a key has five open challenges
    // at most (ADR 0008), and the race here is about reservations.
    let connections: Vec<Connection<'_>> = sources
        .iter()
        .map(|_| device.connect(&client, &pending))
        .collect();
    let start = Barrier::new(sources.len());
    let outcomes: Vec<Result<BackupReport, BackupTreeError>> = std::thread::scope(|scope| {
        let racers: Vec<_> = sources
            .iter()
            .zip(connections)
            .map(|(source, mut connection)| {
                let (start, device) = (&start, &device);
                scope.spawn(move || {
                    start.wait();
                    device.back_up_over(&mut connection, random_root(), &source.0)
                })
            })
            .collect();
        racers
            .into_iter()
            .map(|racer| racer.join().unwrap())
            .collect()
    });

    let after = usage();
    assert_eq!(after.reserved_bytes, 0, "every reservation was settled");
    assert!(after.stored_bytes <= QUOTA);
    let mut expected = before.stored_bytes;
    let mut refused = 0;
    for outcome in &outcomes {
        match outcome {
            Ok(report) => expected += charged(report),
            Err(error) => {
                let (required, _) = quota_refusal(error)
                    .unwrap_or_else(|| panic!("expected a quota refusal, got {error:?}"));
                assert!(
                    after.stored_bytes + required > QUOTA,
                    "a backup was refused that would have fitted"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(
        after.stored_bytes, expected,
        "stored is what was acknowledged"
    );
    assert!(
        (1..20).contains(&refused),
        "{refused} of 20 refused: the race needs both outcomes"
    );
}

/// A root that lists as empty is what a drive that is not mounted looks
/// like. Nothing is recorded as deleted unless the caller says the files
/// are gone.
#[test]
#[ignore = "needs the development stack"]
fn an_empty_root_is_not_taken_for_everything_deleted() {
    let client = client_of(server());
    let (recovery, pending) = claim(&client, "empty");
    let device = Device::of(&pending);
    let words = recovery.words().join(" ");
    let root_id = random_root();

    let source = Scratch::new("empty");
    source.write("a.txt", b"one\n");
    source.write("sub/b.txt", b"two\n");
    let first = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!(first.files_backed_up, 2);

    let unmounted = Scratch::new("empty-unmounted");
    let report = device
        .back_up(&client, &pending, root_id, &unmounted.0)
        .unwrap();
    assert_eq!((report.files_deleted, report.deletions_withheld), (0, 2));
    assert_eq!(report.last_commit_seq, None);
    let restored = Scratch::new("empty-restored");
    let (catalog, _) = restore_on_a_clean_client(&client, "empty", &words, None, &restored.0);
    assert_eq!(catalog.versions().len(), 2);
    assert_eq!(tree(&restored.0.join(root_id.to_string())), tree(&source.0));

    // One file gone among others is an ordinary deletion.
    fs::remove_file(source.0.join("a.txt")).unwrap();
    let report = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!((report.files_deleted, report.deletions_withheld), (1, 0));

    // And the caller can say that an empty root is what it looks like.
    let report = back_up_directory(
        &mut device.connect(&client, &pending),
        &device.repository,
        device.identity,
        root_id,
        &unmounted.0,
        EmptyRoot::RecordDeletions,
    )
    .unwrap();
    assert_eq!((report.files_deleted, report.deletions_withheld), (1, 0));
    let nothing = Scratch::new("empty-nothing");
    let (catalog, report) = restore_on_a_clean_client(&client, "empty", &words, None, &nothing.0);
    assert_eq!(catalog.versions().len(), 4);
    assert_eq!(report.files_restored, 0);
}

/// Passes bytes between a client and the stack and keeps all of them.
fn recording_proxy() -> (ServerUrl, Arc<Mutex<Vec<u8>>>) {
    let upstream = std::env::var("BAKKIT_TEST_SERVER").unwrap();
    let upstream = upstream
        .strip_prefix("http://")
        .expect("the proxy speaks plain HTTP to the development stack")
        .trim_end_matches('/')
        .to_owned();
    assert!(!upstream.contains('/'), "the stack is expected at the root");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&recorded);
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let client = client.unwrap();
            let server = TcpStream::connect(&upstream).unwrap();
            let directions = [
                (client.try_clone().unwrap(), server.try_clone().unwrap()),
                (server, client),
            ];
            for (from, to) in directions {
                let sink = Arc::clone(&sink);
                std::thread::spawn(move || pass(from, to, &sink));
            }
        }
    });
    (
        ServerUrl::parse(&url, LoopbackHttp::Allow).unwrap(),
        recorded,
    )
}

fn pass(mut from: TcpStream, mut to: TcpStream, recorded: &Mutex<Vec<u8>>) {
    let mut buffer = [0; 16 * 1024];
    while let Ok(count @ 1..) = from.read(&mut buffer) {
        recorded.lock().unwrap().extend_from_slice(&buffer[..count]);
        if to.write_all(&buffer[..count]).is_err() {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Write);
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// C07 and C12, the client's half: everything that travels between the
/// client and the server during claim, backup and restore is recorded, and
/// neither the plaintext canaries nor a client secret is in it. The server's
/// half (database, files, logs) is checked by `scripts/verify`, which reads
/// the same list from the file `BAKKIT_TEST_NEEDLES` names.
#[test]
#[ignore = "needs the development stack"]
fn plaintext_and_client_secrets_do_not_leave_the_client() {
    const CONTENT: &str = "bakkit-canary-content-4d1f9a";
    const FILE_NAME: &str = "bakkit-canary-name-83c2e7.txt";
    const DIRECTORY: &str = "bakkit-canary-directory-b05a61";
    const LINK_TARGET: &str = "bakkit-canary-target-e94d30";

    let (proxied, recorded) = recording_proxy();
    let client = client_of(proxied);
    let (recovery, pending) = claim(&client, "canary");
    let device = Device::of(&pending);
    let words = recovery.words().join(" ");

    let source = Scratch::new("canary");
    // Repeated, so that compression has something to do before encryption.
    let text = format!("{CONTENT}\n").repeat(2000);
    source.write(&format!("{DIRECTORY}/{FILE_NAME}"), text.as_bytes());
    std::os::unix::fs::symlink(LINK_TARGET, source.0.join("link")).unwrap();
    let root_id = random_root();
    let report = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!(report.files_backed_up, 2);

    let restored = Scratch::new("canary-restored");
    let (_, report) = restore_on_a_clean_client(&client, "canary", &words, None, &restored.0);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(tree(&restored.0.join(root_id.to_string())), tree(&source.0));

    let (management, read) = (
        pending.secrets.management_auth_seed(),
        pending.secrets.read_auth_seed(),
    );
    let first_words = recovery.words()[..3].join(" ");
    let needles: [(&str, &[u8]); 9] = [
        ("content canary", CONTENT.as_bytes()),
        ("file name canary", FILE_NAME.as_bytes()),
        ("directory name canary", DIRECTORY.as_bytes()),
        ("link target canary", LINK_TARGET.as_bytes()),
        ("recovery words", words.as_bytes()),
        ("first three recovery words", first_words.as_bytes()),
        ("device key seed", &pending.device_seed[..]),
        ("read key seed", read),
        ("management key seed", management),
    ];
    let account = pending.account_id.to_string();

    let traffic = recorded.lock().unwrap();
    // The control: the recording is the conversation, account and all.
    assert!(contains(&traffic, account.as_bytes()));
    assert!(traffic.len() > text.len() / 100);
    for (label, needle) in needles {
        assert!(!contains(&traffic, needle), "{label} went over the wire");
        assert!(
            !contains(&traffic, hex(needle).as_bytes()),
            "{label} went over the wire as hex"
        );
    }

    if let Ok(path) = std::env::var("BAKKIT_TEST_NEEDLES") {
        // What the server does hold: the check that reads this list makes
        // sure with these that it is looking at this server's data.
        let mut list = File::create(path).unwrap();
        writeln!(list, "control\t{}", pending.account_id).unwrap();
        writeln!(list, "control\t{}", pending.repository_id).unwrap();
        for (label, needle) in needles {
            writeln!(list, "{label}\t{}", hex(needle)).unwrap();
        }
    }
}
