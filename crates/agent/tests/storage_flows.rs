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
use std::time::{Duration, SystemTime};

use bakkit_agent::{
    AccountClient, BackupReport, BackupTreeError, Catalog, Change, Connection, EmptyRoot,
    FetchError, LoopbackHttp, PendingClaim, ReadLease, RepositoryIdentity, RestoreReport,
    ServerUrl, Upload, UploadError, back_up_directory, envelope_credentials, fetch_capabilities,
    recover, restore_tree,
};
use bakkit_core::{BackupError, OsRandom, RandomSource, RecoverySecret, Repository, RootId};
use bakkit_protocol::{
    AccountState, Credential, Hex, LifecycleEvent, RemovalReason, Role, Scope, VersionLifecycle,
    VersionState,
};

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
    let lease = ReadLease::open(&mut connection).ok();
    let catalog = Catalog::load(&mut connection, &repository).unwrap();
    let report = restore_tree(
        &mut connection,
        &repository,
        &catalog,
        as_of,
        directory,
        lease,
    )
    .unwrap();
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
    assert_eq!(before.quota_bytes, Some(QUOTA));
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

fn assert_refused<T: std::fmt::Debug>(outcome: Result<T, FetchError>, status: u16, code: &str) {
    match outcome {
        Err(FetchError::Refused {
            status: got,
            code: got_code,
        }) if got == status && got_code == code => {}
        other => panic!("expected {status} {code}, got {other:?}"),
    }
}

/// What the event list says, as (kind, version) in the order it happened.
fn kinds(events: &[LifecycleEvent]) -> Vec<(&str, Option<Hex<16>>)> {
    events
        .iter()
        .map(|event| (event.kind.as_str(), event.version_id))
        .collect()
}

/// R05 over HTTP: a file saved a hundred times with the content it had gets
/// a new time on disk each time and no new version, and nothing is sent. A
/// changed mode is a version, of the content the repository already has.
#[test]
#[ignore = "needs the development stack"]
fn a_file_saved_again_as_it_was_makes_no_version() {
    let client = client_of(server());
    let (recovery, pending) = claim(&client, "resave");
    let device = Device::of(&pending);
    let words = recovery.words().join(" ");
    let root_id = random_root();

    let source = Scratch::new("resave");
    let content = random(300 * 1024);
    let document = source.write("document.bin", &content);
    let note = source.write("note.txt", b"a few words\n");
    let first = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!(first.files_backed_up, 2);
    let before = device.connect(&client, &pending).usage().unwrap();

    let mut connection = device.connect(&client, &pending);
    let started = SystemTime::now();
    for save in 1..=100 {
        for (path, bytes) in [(&document, content.as_slice()), (&note, b"a few words\n")] {
            fs::write(path, bytes).unwrap();
            // A time of its own for every save, whatever the clock's resolution.
            let file = OpenOptions::new().write(true).open(path).unwrap();
            file.set_modified(started + Duration::from_secs(save))
                .unwrap();
        }
        let again = device
            .back_up_over(&mut connection, root_id, &source.0)
            .unwrap();
        assert_eq!(
            (again.files_backed_up, again.files_unchanged),
            (0, 2),
            "save {save}"
        );
        assert_eq!(again.upload.objects_sent, 0, "save {save}");
        assert_eq!(again.last_commit_seq, None, "save {save}");
    }
    assert_eq!(connection.usage().unwrap(), before);

    // Same size, another byte: the time is new as before, and now so is the content.
    let mut changed = content.clone();
    changed[1000] ^= 1;
    fs::write(&document, &changed).unwrap();
    let edited = device
        .back_up_over(&mut connection, root_id, &source.0)
        .unwrap();
    assert_eq!((edited.files_backed_up, edited.files_unchanged), (1, 1));
    assert!(edited.upload.bytes_sent >= 256 * 1024);

    fs::set_permissions(&document, fs::Permissions::from_mode(0o600)).unwrap();
    let mode = device
        .back_up_over(&mut connection, root_id, &source.0)
        .unwrap();
    assert_eq!((mode.files_backed_up, mode.files_unchanged), (1, 1));
    assert_eq!(mode.upload.objects_sent, 1, "the manifest and no chunk");
    assert!(mode.upload.bytes_sent < 4096);
    assert!(mode.upload.objects_already_stored >= 1);

    let restored = Scratch::new("resave-restored");
    let (catalog, report) = restore_on_a_clean_client(&client, "resave", &words, None, &restored.0);
    assert_eq!(catalog.versions().len(), 4, "two files, an edit, a mode");
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    // Not compared as trees: the note comes back with the time of its one
    // version, which is not the time of its last save.
    let restored_root = restored.0.join(root_id.to_string());
    let restored_document = restored_root.join("document.bin");
    assert_eq!(fs::read(&restored_document).unwrap(), changed);
    assert_eq!(
        fs::metadata(&restored_document)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o600
    );
    assert_eq!(
        fs::read(restored_root.join("note.txt")).unwrap(),
        b"a few words\n"
    );
}

/// D01, D03 and D06 over HTTP, as far as a server whose clock cannot be
/// moved shows them: the owner asks for the removal of a version, the
/// version waits out the server's delay and stays readable, a recall holds
/// it and a release gives it back to the normal history. Nothing a client
/// sends carries a time; every deadline is the server's.
#[test]
#[ignore = "needs the development stack"]
fn a_version_is_removed_only_after_the_delay_and_can_be_recalled() {
    const DELAY: i64 = 30 * 86_400;
    let client = client_of(server());
    let (recovery, pending) = claim(&client, "lifecycle");
    let device = Device::of(&pending);
    let words = recovery.words().join(" ");
    let root_id = random_root();
    let account_id = pending.account_id;
    let (management, read) = envelope_credentials(&pending.secrets);

    let source = Scratch::new("lifecycle");
    let old_content = random(300 * 1024);
    let path = source.write("report.bin", &old_content);
    source.write("kept.txt", b"never touched\n");
    let first = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    let first_commit = first.last_commit_seq.unwrap();
    let as_it_was = tree(&source.0);
    fs::write(&path, random(300 * 1024)).unwrap();
    device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();

    let mut reading = Connection::open(&client, account_id, &read, Scope::Read).unwrap();
    let load = |reading: &mut Connection<'_>| Catalog::load(reading, &device.repository).unwrap();
    let catalog = load(&mut reading);
    assert_eq!(catalog.versions().len(), 3);
    let report_versions: Vec<_> = catalog
        .versions()
        .iter()
        .filter(|version| {
            matches!(&version.change, Change::Content { manifest, .. }
                if manifest.relative_path == "report.bin")
        })
        .collect();
    let (old, latest) = (report_versions[0].version_id, report_versions[1].version_id);
    assert!(
        catalog
            .versions()
            .iter()
            .all(|version| version.state == VersionState::Retained && version.eligible_at.is_none())
    );
    let untouched = reading.lifecycle().unwrap();
    assert_eq!(untouched.account_state, AccountState::Active);
    assert_eq!(untouched.policy.deletion_protection_days, 30);
    assert!(!untouched.policy.retention.enabled, "the gate G1 is open");
    assert_eq!(
        (untouched.versions.retained, untouched.versions.pending),
        (3, 0)
    );
    assert_eq!(untouched.versions.next_eligible_at, None);
    assert_eq!(
        untouched.bytes.pending_bytes + untouched.bytes.held_bytes,
        0
    );

    // Only the management key asks for a removal, and only of a version there is.
    assert_refused(
        client.schedule_removal(account_id, &read, old),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    assert_refused(
        client.schedule_removal(account_id, &device.credential, old),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    assert_refused(
        client.schedule_removal(account_id, &management, Hex([0xee; 16])),
        404,
        "VERSION_NOT_FOUND",
    );
    assert_refused(
        client.recall_version(account_id, &management, old),
        409,
        "VERSION_NOT_PENDING",
    );
    assert_eq!(
        load(&mut reading).versions(),
        catalog.versions(),
        "a refusal changes nothing"
    );

    let scheduled = client
        .schedule_removal(account_id, &management, old)
        .unwrap();
    let after = reading.lifecycle().unwrap();
    assert_eq!(scheduled.version_id, old);
    assert_eq!(scheduled.state, VersionState::Pending);
    assert_eq!(scheduled.reason, Some(RemovalReason::Requested));
    let deadline = scheduled.eligible_at.unwrap();
    assert!(
        (untouched.server_time + DELAY..=after.server_time + DELAY).contains(&deadline),
        "the deadline {deadline} is not the server's time plus thirty days"
    );
    // Asked again, it is the same removal with the same deadline.
    assert_eq!(
        client
            .schedule_removal(account_id, &management, old)
            .unwrap(),
        scheduled
    );

    assert_eq!((after.versions.retained, after.versions.pending), (2, 1));
    assert_eq!(after.versions.next_eligible_at, Some(deadline));
    // What only the pending version reaches is charged as before, by name.
    assert!(after.bytes.pending_bytes >= 300 * 1024);
    assert_eq!(after.bytes.stored_bytes, untouched.bytes.stored_bytes);
    let parts = |status: &bakkit_protocol::LifecycleStatus| {
        status.bytes.retained_bytes
            + status.bytes.held_bytes
            + status.bytes.pending_bytes
            + status.bytes.other_bytes
    };
    assert_eq!(parts(&after), after.bytes.stored_bytes);

    // A pending version is listed with its deadline and restores byte for byte.
    let listed = load(&mut reading);
    let pending_version = listed
        .versions()
        .iter()
        .find(|version| version.version_id == old)
        .unwrap();
    assert_eq!(pending_version.state, VersionState::Pending);
    assert_eq!(pending_version.eligible_at, Some(deadline));
    let then = Scratch::new("lifecycle-then");
    let (_, report) =
        restore_on_a_clean_client(&client, "lifecycle", &words, Some(first_commit), &then.0);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(!report.unprotected, "the restore held a read lease");
    assert_eq!(tree(&then.0.join(root_id.to_string())), as_it_was);

    let recalled = client.recall_version(account_id, &management, old).unwrap();
    assert_eq!(recalled.state, VersionState::Held);
    assert_eq!((recalled.reason, recalled.eligible_at), (None, None));
    assert!(recalled.deletion_generation > scheduled.deletion_generation);
    assert_refused(
        client.schedule_removal(account_id, &management, old),
        409,
        "VERSION_HELD",
    );
    let held = reading.lifecycle().unwrap();
    assert_eq!(
        (
            held.versions.retained,
            held.versions.pending,
            held.versions.held
        ),
        (2, 0, 1)
    );
    assert_eq!(held.versions.next_eligible_at, None);
    assert_eq!(
        (held.bytes.held_bytes, held.bytes.pending_bytes),
        (after.bytes.pending_bytes, 0)
    );

    // With no retention policy at work the released version is history again.
    let released = client.release_hold(account_id, &management, old).unwrap();
    assert_eq!(released.state, VersionState::Retained);
    assert_eq!(released.eligible_at, None);
    assert_eq!(reading.lifecycle().unwrap().bytes, untouched.bytes);

    // The latest version of a file on its way out is no backup of the file:
    // the next run stores the file again, and has nothing but a manifest to send.
    let leaving = client
        .schedule_removal(account_id, &management, latest)
        .unwrap();
    assert_eq!(leaving.state, VersionState::Pending);
    let again = device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!((again.files_backed_up, again.files_unchanged), (1, 1));
    assert_eq!(again.upload.objects_sent, 1);
    let now = Scratch::new("lifecycle-now");
    let (catalog, report) = restore_on_a_clean_client(&client, "lifecycle", &words, None, &now.0);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(tree(&now.0.join(root_id.to_string())), tree(&source.0));
    assert_eq!(catalog.versions().len(), 4);

    let events = reading.events_after(0).unwrap();
    assert_eq!(
        kinds(&events),
        [
            ("removal_requested", Some(old)),
            ("version_recalled", Some(old)),
            ("hold_released", Some(old)),
            ("removal_requested", Some(latest)),
        ]
    );
    assert_eq!(events[0].eligible_at, Some(deadline));
    assert_eq!(events[0].reason, Some(RemovalReason::Requested));
    assert_eq!(
        kinds(&reading.events_after(events[2].event_id).unwrap()),
        [("removal_requested", Some(latest))]
    );
}

/// D10 and D11 over HTTP: a scheduled closure stops backups at once and
/// removes nothing, a machine with nothing but the words still restores
/// everything while it is pending, and a cancellation leaves the history
/// as it was.
#[test]
#[ignore = "needs the development stack"]
fn recovery_works_while_a_closure_is_pending_and_after_it_is_cancelled() {
    const DELAY: i64 = 30 * 86_400;
    let client = client_of(server());
    let (recovery, pending) = claim(&client, "exit");
    let device = Device::of(&pending);
    let words = recovery.words().join(" ");
    let root_id = random_root();
    let account_id = pending.account_id;
    let (management, read) = envelope_credentials(&pending.secrets);

    let source = Scratch::new("exit");
    source.write("a.txt", b"one\n");
    let path = source.write("sub/b.bin", &random(300 * 1024));
    device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    fs::write(&path, random(300 * 1024)).unwrap();
    device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    let mut reading = Connection::open(&client, account_id, &read, Scope::Read).unwrap();
    let catalog = Catalog::load(&mut reading, &device.repository).unwrap();
    let replaced = catalog.versions()[1].version_id;
    client
        .schedule_removal(account_id, &management, replaced)
        .unwrap();
    let before = reading.lifecycle().unwrap();

    // A device key closes nothing.
    assert_refused(
        client.schedule_closure(account_id, &device.credential, 30),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    let scheduled = client
        .schedule_closure(account_id, &management, 30)
        .unwrap();
    let closing = reading.lifecycle().unwrap();
    assert_eq!(closing.account_state, AccountState::ClosurePending);
    let closure = closing.closure.clone().unwrap();
    assert_eq!(scheduled.eligible_at, Some(closure.eligible_at));
    assert!(
        (before.server_time + DELAY..=closing.server_time + DELAY).contains(&closure.eligible_at)
    );
    // A second request does not move the deadline.
    assert_refused(
        client.schedule_closure(account_id, &management, 30),
        409,
        "ACCOUNT_STATE_FORBIDS",
    );
    assert_eq!(reading.lifecycle().unwrap().closure, Some(closure));

    // Backups have stopped; everything committed is where it was.
    source.write("late.txt", b"written after the closure\n");
    assert_refused(
        Connection::open(&client, account_id, &device.credential, Scope::Backup).map(drop),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    assert_eq!(closing.versions, before.versions);
    assert_eq!(closing.bytes, before.bytes);
    // One version at a time is not what a closing account is asked for.
    assert_refused(
        client.recall_version(account_id, &management, replaced),
        409,
        "ACCOUNT_STATE_FORBIDS",
    );

    fs::remove_file(source.0.join("late.txt")).unwrap();
    let during = Scratch::new("exit-during");
    let fresh = client_of(server());
    let (listed, report) = restore_on_a_clean_client(&fresh, "exit", &words, None, &during.0);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(!report.unprotected);
    // The history is the one from before the closure, the pending version
    // in it with the deadline it had.
    assert_eq!(listed.versions().len(), 3);
    for (now, then) in listed.versions().iter().zip(catalog.versions()) {
        assert_eq!(
            (now.version_id, &now.change),
            (then.version_id, &then.change)
        );
        let expected = if now.version_id == replaced {
            (VersionState::Pending, before.versions.next_eligible_at)
        } else {
            (VersionState::Retained, None)
        };
        assert_eq!((now.state, now.eligible_at), expected);
    }
    assert_eq!(tree(&during.0.join(root_id.to_string())), tree(&source.0));

    let cancelled = client.cancel_closure(account_id, &management).unwrap();
    assert_eq!(cancelled.state, Some(AccountState::Active));
    let active = reading.lifecycle().unwrap();
    assert_eq!(active.account_state, AccountState::Active);
    assert_eq!(active.closure, None);
    assert_eq!(active.versions, before.versions);
    assert_eq!(active.bytes, before.bytes);
    // The version that was pending before the closure can be recalled again.
    let recalled = client
        .recall_version(account_id, &management, replaced)
        .unwrap();
    assert_eq!(recalled.state, VersionState::Held);

    // The closure revoked the device, and the cancellation did not bring it back.
    assert_refused(
        Connection::open(&client, account_id, &device.credential, Scope::Backup).map(drop),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    let mut seed = [0; 32];
    OsRandom.fill(&mut seed);
    let enrolled = Device {
        credential: Credential::from_seed(Role::Device, &seed),
        repository: Repository::new(account_id, pending.repository_id, &pending.secrets),
        identity: device.identity,
    };
    client
        .enroll_device(account_id, &management, enrolled.credential.public_key())
        .unwrap();
    source.write("late.txt", b"written after the cancellation\n");
    let resumed = enrolled
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    assert_eq!((resumed.files_backed_up, resumed.files_unchanged), (1, 2));

    let after = Scratch::new("exit-after");
    let (_, report) = restore_on_a_clean_client(&fresh, "exit", &words, None, &after.0);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(tree(&after.0.join(root_id.to_string())), tree(&source.0));

    let events = reading.events_after(0).unwrap();
    assert_eq!(
        kinds(&events),
        [
            ("removal_requested", Some(replaced)),
            ("closure_scheduled", None),
            ("closure_cancelled", None),
            ("version_recalled", Some(replaced)),
        ]
    );
    assert_eq!(events[1].eligible_at, scheduled.eligible_at);
}

/// W02, with the client the browser runs: after recovery it holds the read
/// key and, for one request at a time, the management key. The read key
/// reads and takes leases; it opens no other session, signs no operation
/// and uploads nothing, and what it tried leaves no trace. The management
/// key does the owner's operations and opens no session at all, so it
/// neither reads nor uploads. `ManagementTest` on the server tries a read
/// session's token at every route of the table.
#[test]
#[ignore = "needs the development stack"]
fn the_read_key_changes_nothing_and_the_management_key_only_what_is_its_own() {
    let client = client_of(server());
    let (recovery, pending) = claim(&client, "web-roles");
    let device = Device::of(&pending);
    let root_id = random_root();
    let source = Scratch::new("web-roles");
    let path = source.write("a.txt", b"first\n");
    device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    fs::write(&path, b"second\n").unwrap();
    device
        .back_up(&client, &pending, root_id, &source.0)
        .unwrap();
    let device_key = device.credential.key_id();
    let identity = device.identity;
    let words = recovery.words().join(" ");
    drop((recovery, device));

    // What a browser has: the address, the alias, the words.
    let recovered = recover(
        &client,
        "web-roles",
        &RecoverySecret::parse(&words).unwrap(),
    )
    .unwrap();
    let account_id = recovered.account_id;
    let repository = Repository::new(account_id, recovered.repository_id, &recovered.secrets);
    let (management, read) = envelope_credentials(&recovered.secrets);
    let mut reading = Connection::open(&client, account_id, &read, Scope::Read).unwrap();
    let facts = |reading: &mut Connection<'_>| {
        let catalog = Catalog::load(reading, &repository).unwrap();
        let versions: Vec<_> = catalog
            .versions()
            .iter()
            .map(|version| (version.version_id, version.state, version.eligible_at))
            .collect();
        let status = reading.lifecycle().unwrap();
        format!(
            "{versions:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            status.account_state,
            status.generation,
            status.closure,
            status.versions,
            status.bytes,
            reading.events_after(0).unwrap(),
        )
    };
    let before = facts(&mut reading);
    let old = Catalog::load(&mut reading, &repository).unwrap().versions()[0].version_id;

    // The read key: no session but a read session, and no operation.
    assert_refused(
        client.open_session(account_id, &read, Scope::Backup),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    let mut seed = [0; 32];
    bakkit_core::RandomSource::fill(&mut OsRandom, &mut seed);
    let another = Credential::from_seed(Role::Device, &seed);
    let refused = [
        client.schedule_removal(account_id, &read, old).map(drop),
        client.recall_version(account_id, &read, old).map(drop),
        client.release_hold(account_id, &read, old).map(drop),
        client.schedule_closure(account_id, &read, 30).map(drop),
        client.cancel_closure(account_id, &read).map(drop),
        client
            .enroll_device(account_id, &read, another.public_key())
            .map(drop),
        client
            .revoke_device(account_id, &read, device_key)
            .map(drop),
    ];
    for outcome in refused {
        assert_refused(outcome, 403, "KEY_NOT_AUTHORIZED");
    }
    // A read session at the upload routes, through the code that backs up:
    // a changed file, so that there is something to send.
    fs::write(&path, b"third\n").unwrap();
    match back_up_directory(
        &mut reading,
        &repository,
        identity,
        root_id,
        &source.0,
        EmptyRoot::KeepFiles,
    ) {
        Err(error) => assert!(
            format!("{error:?}").contains("SCOPE_NOT_SUFFICIENT"),
            "{error:?}"
        ),
        Ok(_) => panic!("a read session was let into an upload"),
    }
    match Upload::begin(identity).abort(&mut reading) {
        Err(UploadError::Server(FetchError::Refused { status: 403, code }))
            if code == "SCOPE_NOT_SUFFICIENT" => {}
        other => panic!("a read session was let into an upload: {other:?}"),
    }
    assert_eq!(facts(&mut reading), before, "the read key left a trace");

    // The management key: no session of any scope, so no reading and no upload.
    for scope in [Scope::Read, Scope::Backup] {
        assert_refused(
            client.open_session(account_id, &management, scope),
            403,
            "KEY_NOT_AUTHORIZED",
        );
    }
    assert_eq!(facts(&mut reading), before);
    // And what it is for.
    let state = |outcome: Result<VersionLifecycle, FetchError>| outcome.unwrap().state;
    assert_eq!(
        state(client.schedule_removal(account_id, &management, old)),
        VersionState::Pending
    );
    assert_eq!(
        state(client.recall_version(account_id, &management, old)),
        VersionState::Held
    );
    assert_eq!(
        state(client.release_hold(account_id, &management, old)),
        VersionState::Retained
    );
    client
        .schedule_closure(account_id, &management, 30)
        .unwrap();
    assert_eq!(
        reading.lifecycle().unwrap().account_state,
        AccountState::ClosurePending
    );
    client.cancel_closure(account_id, &management).unwrap();
    assert_eq!(
        reading.lifecycle().unwrap().account_state,
        AccountState::Active
    );
    // Everything that was there is still read.
    let catalog = Catalog::load(&mut reading, &repository).unwrap();
    assert_eq!(catalog.versions().len(), 2);
    assert!(
        catalog
            .versions()
            .iter()
            .all(|version| version.state == VersionState::Retained)
    );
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
