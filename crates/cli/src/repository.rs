// SPDX-License-Identifier: AGPL-3.0-or-later
//! The commands that work with an account: claim, backup, history, restore.
//!
//! Recovery words are read from standard input and never taken as an
//! argument, where the process list and the shell history would keep them.

use std::error::Error;
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use bakkit_agent::{
    AccountClient, Catalog, Change, Connection, EmptyRoot, FetchError, LoopbackHttp, PendingClaim,
    RepositoryIdentity, ServerUrl, SkipReason, back_up_directory, envelope_credentials,
    fetch_capabilities, recover, restore_tree,
};
use bakkit_core::{OsRandom, REPOSITORY_FORMAT_VERSION, RecoverySecret, Repository};
use bakkit_protocol::{Credential, Role, Scope};
use zeroize::Zeroizing;

use crate::arguments::Arguments;
use crate::state::StateDirectory;

type Outcome = Result<(), Box<dyn Error>>;

fn connect(arguments: &Arguments, server_url: &str) -> Result<AccountClient, Box<dyn Error>> {
    let loopback_http = if arguments.allow_loopback_http {
        LoopbackHttp::Allow
    } else {
        LoopbackHttp::Refuse
    };
    let server = ServerUrl::parse(server_url, loopback_http)?;
    let capabilities = fetch_capabilities(&server)?;
    capabilities.check_compatible(REPOSITORY_FORMAT_VERSION)?;
    // The audience of every signature this run makes.
    let server_id = capabilities.server_id.parse()?;
    Ok(AccountClient::new(server, server_id))
}

fn state(arguments: &Arguments) -> Result<StateDirectory, Box<dyn Error>> {
    let path = arguments
        .state
        .as_deref()
        .ok_or("this command needs --state <directory>")?;
    Ok(StateDirectory::new(path))
}

fn recovery_words_from_stdin() -> Result<RecoverySecret, Box<dyn Error>> {
    let mut input = Zeroizing::new(String::new());
    io::stdin().read_to_string(&mut input)?;
    Ok(RecoverySecret::parse(&input)?)
}

/// Claims the account for a new repository. The recovery words are the only
/// thing on standard output, so a script can keep them without parsing.
/// They are written before the claim is sent: from the moment the server
/// may have made the claim, they must not exist in this process alone.
pub fn claim(arguments: &Arguments, server_url: &str) -> Outcome {
    let state = state(arguments)?;
    let client = connect(arguments, server_url)?;
    let account = client.lookup(&arguments.alias)?;
    let recovery = RecoverySecret::generate(&mut OsRandom);
    let pending = PendingClaim::prepare(&account, &recovery, &mut OsRandom)?;
    // Before the claim is sent: an answer that gets lost must not leave a
    // claimed account whose device key exists nowhere.
    state.store_device_seed(&pending.device_seed)?;
    println!("{}", recovery.words().join(" "));
    io::stdout().flush()?;
    match submit(&client, &pending) {
        Ok(()) => {
            eprintln!("The account is claimed. The recovery words above are the only way back to");
            eprintln!("the backups when this device is lost. They are not shown again.");
            Ok(())
        }
        // The server said no to the only attempt it can have seen, so
        // nothing is claimed with this key and the next attempt needs the
        // place for its own.
        Err(Unclaimed::Refused(error)) => {
            state.discard_device_seed()?;
            eprintln!("The claim was refused. The words above open nothing.");
            Err(error.into())
        }
        Err(Unclaimed::Unknown(error)) => {
            eprintln!("No answer arrived, so the account may be claimed now or not. If it is,");
            eprintln!("the recovery words above and the device key in the state directory are");
            eprintln!("its only keys. Keep both until `bakkit history` with these words has");
            eprintln!("shown which it is.");
            Err(error.into())
        }
    }
}

enum Unclaimed {
    /// Every attempt was answered, the last one with a refusal.
    Refused(FetchError),
    /// At least one attempt ended without an answer: the server may have
    /// made the claim then, whatever it said to a later attempt.
    Unknown(FetchError),
}

/// Sends the claim, again when no answer came: the same claim twice is
/// answered like the first time.
fn submit(client: &AccountClient, pending: &PendingClaim) -> Result<(), Unclaimed> {
    const ATTEMPTS: u32 = 3;
    let mut unanswered = false;
    let mut attempt = 1;
    loop {
        let error = match client.submit_claim(pending) {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        let refused = matches!(error.status(), Some(400..=499));
        if refused && !unanswered {
            return Err(Unclaimed::Refused(error));
        }
        if refused || attempt == ATTEMPTS {
            return Err(Unclaimed::Unknown(error));
        }
        unanswered = true;
        attempt += 1;
        std::thread::sleep(Duration::from_secs(1));
    }
}

pub fn backup(arguments: &Arguments, server_url: &str, directory: &str) -> Outcome {
    let state = state(arguments)?;
    let device = Credential::from_seed(Role::Device, &*state.device_seed()?);
    let root_id = state.root_for(Path::new(directory))?;
    let client = connect(arguments, server_url)?;
    let recovered = recover(&client, &arguments.alias, &recovery_words_from_stdin()?)?;
    let repository = Repository::new(
        recovered.account_id,
        recovered.repository_id,
        &recovered.secrets,
    );
    let mut connection = Connection::open(&client, recovered.account_id, &device, Scope::Backup)?;
    let report = back_up_directory(
        &mut connection,
        &repository,
        RepositoryIdentity {
            repository_id: recovered.repository_id,
            epoch: recovered.epoch,
        },
        root_id,
        Path::new(directory),
        if arguments.empty_is_deleted {
            EmptyRoot::RecordDeletions
        } else {
            EmptyRoot::KeepFiles
        },
    )?;

    println!("root: {root_id}");
    println!("files_backed_up: {}", report.files_backed_up);
    println!("files_unchanged: {}", report.files_unchanged);
    println!("files_deleted: {}", report.files_deleted);
    println!("bytes_read: {}", report.bytes_read);
    println!("objects_sent: {}", report.upload.objects_sent);
    println!("bytes_sent: {}", report.upload.bytes_sent);
    println!(
        "objects_already_stored: {}",
        report.upload.objects_already_stored
    );
    if let Some(commit_seq) = report.last_commit_seq {
        println!("last_commit_seq: {commit_seq}");
    }
    let mut not_backed_up = 0;
    for skipped in &report.skipped {
        eprintln!("skipped {}: {}", skipped.path.display(), skipped.reason);
        if !matches!(skipped.reason, SkipReason::SpecialFile) {
            not_backed_up += 1;
        }
    }
    if not_backed_up > 0 {
        return Err(format!("{not_backed_up} entries could not be backed up").into());
    }
    if report.deletions_withheld > 0 {
        return Err(format!(
            "{directory} is empty and its last backup had {} files. Nothing was recorded: \
             a drive that is not mounted looks like this. If the files were deleted, \
             run again with --empty-is-deleted",
            report.deletions_withheld
        )
        .into());
    }
    Ok(())
}

/// Opens the repository with the recovery words alone: no state directory,
/// no device key. What an empty machine can do.
fn open_for_reading<T>(
    arguments: &Arguments,
    server_url: &str,
    read: impl FnOnce(&mut Connection<'_>, &Repository) -> Result<T, Box<dyn Error>>,
) -> Result<T, Box<dyn Error>> {
    let client = connect(arguments, server_url)?;
    let recovered = recover(&client, &arguments.alias, &recovery_words_from_stdin()?)?;
    let repository = Repository::new(
        recovered.account_id,
        recovered.repository_id,
        &recovered.secrets,
    );
    let (_, read_credential) = envelope_credentials(&recovered.secrets);
    let mut connection =
        Connection::open(&client, recovered.account_id, &read_credential, Scope::Read)?;
    read(&mut connection, &repository)
}

pub fn history(arguments: &Arguments, server_url: &str) -> Outcome {
    open_for_reading(arguments, server_url, |connection, repository| {
        let catalog = Catalog::load(connection, repository)?;
        for version in catalog.versions() {
            let (what, size, path) = match &version.change {
                Change::Content { manifest, .. } => {
                    ("content", manifest.size, manifest.relative_path.as_str())
                }
                Change::Deleted => ("deleted", 0, ""),
                Change::Unreadable => ("unreadable", 0, ""),
            };
            println!(
                "{}\t{}\t{}\t{}\t{what}\t{size}\t{path}",
                version.commit_seq, version.received_at, version.root_id, version.file_id,
            );
        }
        Ok(())
    })
}

pub fn restore(arguments: &Arguments, server_url: &str, directory: &str) -> Outcome {
    let as_of = arguments.as_of;
    open_for_reading(arguments, server_url, |connection, repository| {
        let catalog = Catalog::load(connection, repository)?;
        if let (Some(as_of), Some(last)) = (as_of, catalog.last_commit_seq())
            && as_of > last
        {
            return Err(format!("--as-of {as_of} is after the last commit, {last}").into());
        }
        let report = restore_tree(
            connection,
            repository,
            &catalog,
            as_of,
            Path::new(directory),
        )?;
        println!("files_restored: {}", report.files_restored);
        println!("bytes_restored: {}", report.bytes_restored);
        for failure in &report.failures {
            eprintln!("not restored {}: {}", failure.path.display(), failure.error);
        }
        for path in &report.reference_mismatches {
            eprintln!(
                "restored {}, but the server's record of its objects is not what the backing-up device signed",
                path.display()
            );
        }
        for lost in &report.unreadable {
            eprintln!(
                "not restored: version {} of file {} in root {} cannot be read",
                lost.commit_seq, lost.file_id, lost.root_id
            );
        }
        let problems =
            report.failures.len() + report.reference_mismatches.len() + report.unreadable.len();
        if problems > 0 {
            return Err(format!("{problems} files need attention").into());
        }
        Ok(())
    })
}
