// SPDX-License-Identifier: AGPL-3.0-or-later
//! The soak of the release candidate (plan, M9): the agent as a process
//! that is nothing but the agent runs it, on real time, with the kernel's
//! file events and its control socket, through a day of the changes a
//! person makes. Ignored by default: `scripts/soak` runs it for a day
//! against a stack of its own, and `scripts/verify` for a few minutes.
//!
//! Every minute a line goes to `agent.csv` in `BAKKIT_SOAK_OUT`: the
//! process's resident memory, open files and threads, the agent's state as
//! the socket reports it, its queue and spool, and the size of its state
//! directory. The test fails only on what is clearly a leak, comparing the
//! last quarter of the run with the first, and unless the words restore
//! the folder as it is at the end. The curves are for the owner to judge.
//!
//! The keyring is a stand-in: the soak never asks the user's.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use bakkit_agent::agent::{
    self, AgentState, NoSecret, Request, Response, SecretSource, Server, Service, StateDir, Status,
    Timing, claim_account,
};
use bakkit_agent::{
    AccountClient, Catalog, Connection, LoopbackHttp, ReadLease, ServerUrl, envelope_credentials,
    fetch_capabilities, recover, restore_tree,
};
use bakkit_core::{OsRandom, RandomSource, RecoverySecret, Repository};
use bakkit_protocol::{AccountState, Scope};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const ALIAS: &str = "soak";
const STEP: Duration = Duration::from_secs(5);
/// Steps between two samples: a minute.
const SAMPLE_EVERY: u64 = 12;
const NOTES: usize = 200;
const KEPT_NEW_FILES: usize = 50;

struct Keyring;

impl SecretSource for Keyring {
    fn secret(&self) -> Result<Zeroizing<Vec<u8>>, NoSecret> {
        Ok(Zeroizing::new(
            b"what the Secret portal would hand the soak".to_vec(),
        ))
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set; scripts/soak sets it"))
}

fn random(length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];
    OsRandom.fill(&mut bytes);
    bytes
}

fn below(limit: usize) -> usize {
    let mut bytes = [0; 8];
    OsRandom.fill(&mut bytes);
    (u64::from_le_bytes(bytes) % limit as u64) as usize
}

fn ask(directory: &StateDir, request: Request) -> Response {
    let response = agent::request(directory, &request).unwrap();
    assert!(response.ok, "{request:?}: {:?}", response.message);
    response
}

/// The running agent's status, through its socket as the window asks.
fn status(directory: &StateDir) -> Status {
    let response = ask(directory, Request::Status);
    assert!(response.running, "the agent no longer runs");
    response.status.expect("a status answers with the status")
}

fn proc_status(field: &str) -> u64 {
    fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(field))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| panic!("/proc/self/status has no {field}"))
}

fn bytes_below(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(metadata) if metadata.is_dir() => bytes_below(&entry.path()),
            Ok(metadata) => metadata.len(),
            Err(_) => 0,
        })
        .sum()
}

/// The files below `directory` by relative path, each with the SHA-256 of
/// its content.
fn hashes_below(directory: &Path) -> BTreeMap<String, [u8; 32]> {
    let mut found = BTreeMap::new();
    let mut pending = vec![(directory.to_path_buf(), String::new())];
    while let Some((path, prefix)) = pending.pop() {
        for entry in fs::read_dir(&path).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().to_str().unwrap());
            if entry.metadata().unwrap().is_dir() {
                pending.push((entry.path(), format!("{name}/")));
            } else {
                found.insert(name, Sha256::digest(fs::read(entry.path()).unwrap()).into());
            }
        }
    }
    found
}

/// What a person does to a folder, by the number of the five-second step:
/// a note edited every step; a new file every minute, the oldest of them
/// deleted once there are fifty; fifty notes saved at once every ten
/// minutes; a large file renamed every hour. The first of each comes within
/// four minutes, so that the short run of the verifier sees every kind.
fn change(folder: &Path, step: u64, new_files: &mut Vec<PathBuf>) {
    let note = |n: usize| folder.join(format!("notes/{n:03}.txt"));
    let edited = note(below(NOTES));
    let mut text = fs::read(&edited).unwrap();
    text.extend_from_slice(format!("step {step}\n").as_bytes());
    fs::write(&edited, text).unwrap();
    if step.is_multiple_of(12) {
        let path = folder.join(format!("new/{step:08}.bin"));
        fs::write(&path, random(512 * 1024)).unwrap();
        new_files.push(path);
        if new_files.len() > KEPT_NEW_FILES {
            fs::remove_file(new_files.remove(0)).unwrap();
        }
    }
    if step % 120 == 30 {
        for n in 0..50 {
            fs::write(note(n), random(1000 + below(4000))).unwrap();
        }
    }
    if step % 720 == 40 {
        let (a, b) = (folder.join("large/a.bin"), folder.join("large/b.bin"));
        let (from, to) = if a.exists() { (a, b) } else { (b, a) };
        fs::rename(from, to).unwrap();
    }
}

struct Sample {
    rss_kib: u64,
    fds: u64,
    threads: u64,
}

/// The largest value in the first and in the last quarter of the samples.
fn quarters(samples: &[Sample], value: impl Fn(&Sample) -> u64) -> (u64, u64) {
    let quarter = (samples.len() / 4).max(1);
    let first = samples[..quarter].iter().map(&value).max().unwrap();
    let last = samples[samples.len() - quarter..]
        .iter()
        .map(&value)
        .max()
        .unwrap();
    (first, last)
}

/// Waits until the agent has sent everything and stayed idle for a minute.
fn settled(directory: &StateDir) -> Option<u64> {
    let since = Instant::now();
    let mut last = None;
    let mut quiet = 0;
    while quiet < 6 {
        thread::sleep(Duration::from_secs(10));
        let now = status(directory);
        assert!(
            since.elapsed() < Duration::from_secs(1800),
            "the agent did not send the last changes in half an hour: {now:#?}"
        );
        let idle = now.state == AgentState::IdleProtected
            && now.queued_paths == 0
            && now.spooled_versions == 0;
        quiet = if idle && now.last_commit_seq == last {
            quiet + 1
        } else {
            0
        };
        last = now.last_commit_seq;
    }
    last
}

#[test]
#[ignore = "runs for minutes to a day against a server; scripts/soak and scripts/verify start it"]
fn the_agent_runs_for_a_day_in_bounded_resources() {
    let seconds: u64 = env("BAKKIT_SOAK_SECONDS")
        .parse()
        .expect("BAKKIT_SOAK_SECONDS is a number of seconds");
    let out = PathBuf::from(env("BAKKIT_SOAK_OUT"));
    let url = env("BAKKIT_TEST_SERVER");
    let work = out.join("work");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).unwrap();
    let work = work.canonicalize().unwrap();

    let server = ServerUrl::parse(&url, LoopbackHttp::Allow).unwrap();
    let server_id = fetch_capabilities(&server)
        .unwrap()
        .server_id
        .parse()
        .unwrap();
    let client = AccountClient::new(server, server_id);
    let account = client.lookup(ALIAS).unwrap();
    assert_eq!(
        account.state,
        AccountState::Unclaimed,
        "the stack is not fresh"
    );
    let recovery = RecoverySecret::generate(&mut OsRandom);
    let directory = StateDir::at(work.join("state"), work.join("run"));
    let server = Server {
        accounts: &client,
        url: &url,
        allow_loopback_http: true,
        alias: ALIAS,
    };
    claim_account(&directory, &Keyring, server, &account, &recovery).unwrap();

    let folder = work.join("folder");
    for part in ["notes", "new", "large"] {
        fs::create_dir_all(folder.join(part)).unwrap();
    }
    for n in 0..NOTES {
        fs::write(folder.join(format!("notes/{n:03}.txt")), random(2000)).unwrap();
    }
    fs::write(folder.join("large/a.bin"), random(2 << 20)).unwrap();
    // Carried out on the state directory: no agent runs yet.
    ask(
        &directory,
        Request::AddRoot {
            path: folder.clone(),
        },
    );
    // As the desktop starts it: the service holds the state directory once
    // it returns, so a request until the socket is up waits for it.
    let service =
        Arc::new(Service::start(directory.clone(), Box::new(Keyring), Timing::default()).unwrap());
    let socket = thread::spawn({
        let service = Arc::clone(&service);
        let directory = directory.clone();
        move || agent::serve(&service, &directory, || {})
    });

    let mut csv = File::create(out.join("agent.csv")).unwrap();
    writeln!(
        csv,
        "elapsed_s,rss_kib,fds,threads,state,queued_paths,spooled_versions,spool_bytes,\
         last_commit_seq,state_dir_bytes,issues"
    )
    .unwrap();
    let started = Instant::now();
    let mut samples = Vec::new();
    let mut new_files = Vec::new();
    let mut step = 0;
    while started.elapsed().as_secs() < seconds {
        step += 1;
        change(&folder, step, &mut new_files);
        if step.is_multiple_of(SAMPLE_EVERY) {
            let now = status(&directory);
            let sample = Sample {
                rss_kib: proc_status("VmRSS:"),
                fds: fs::read_dir("/proc/self/fd").unwrap().count() as u64,
                threads: proc_status("Threads:"),
            };
            let issues: Vec<&str> = now.issues.iter().map(|issue| issue.kind.as_str()).collect();
            writeln!(
                csv,
                "{},{},{},{},{},{},{},{},{},{},{}",
                started.elapsed().as_secs(),
                sample.rss_kib,
                sample.fds,
                sample.threads,
                now.state,
                now.queued_paths,
                now.spooled_versions,
                now.spool_bytes,
                now.last_commit_seq
                    .map_or(String::new(), |seq| seq.to_string()),
                bytes_below(&work.join("state")),
                issues.join(" "),
            )
            .unwrap();
            csv.flush().unwrap();
            samples.push(sample);
        }
        thread::sleep(STEP);
    }
    assert!(!samples.is_empty(), "the run was shorter than a minute");

    let last_commit = settled(&directory);
    ask(&directory, Request::Quit);
    socket.join().unwrap().unwrap();
    service.stop().unwrap();

    let recovered = recover(&client, ALIAS, &recovery).unwrap();
    let repository = Repository::new(
        recovered.account_id,
        recovered.repository_id,
        &recovered.secrets,
    );
    let (_, read) = envelope_credentials(&recovered.secrets);
    let mut connection =
        Connection::open(&client, recovered.account_id, &read, Scope::Read).unwrap();
    let lease = ReadLease::open(&mut connection).ok();
    let catalog = Catalog::load(&mut connection, &repository).unwrap();
    let target = work.join("restored");
    let report =
        restore_tree(&mut connection, &repository, &catalog, None, &target, lease).unwrap();
    assert!(
        report.failures.is_empty() && report.unreadable.is_empty(),
        "{report:?}"
    );
    let roots: Vec<PathBuf> = fs::read_dir(&target)
        .unwrap()
        .map(|root| root.unwrap().path())
        .collect();
    assert_eq!(roots.len(), 1);
    assert!(
        hashes_below(&roots[0]) == hashes_below(&folder),
        "the words do not restore the folder as it is"
    );

    let (rss_first, rss_last) = quarters(&samples, |sample| sample.rss_kib);
    let (fds_first, fds_last) = quarters(&samples, |sample| sample.fds);
    let (threads_first, threads_last) = quarters(&samples, |sample| sample.threads);
    let summary = format!(
        "{} s, {step} changes, {} samples. Resident memory at most {rss_first} KiB in the \
         first quarter and {rss_last} KiB in the last; open files {fds_first} and {fds_last}; \
         threads {threads_first} and {threads_last}. Last commit {last_commit:?}; the words \
         restore the folder as it is.",
        started.elapsed().as_secs(),
        samples.len(),
    );
    fs::write(out.join("summary.txt"), format!("{summary}\n")).unwrap();
    println!("{summary}");
    assert!(
        rss_last <= rss_first * 3 / 2 + 64 * 1024,
        "resident memory grew: {summary}"
    );
    assert!(fds_last <= fds_first + 16, "open files grew: {summary}");
    assert!(threads_last <= threads_first + 4, "threads grew: {summary}");
}
