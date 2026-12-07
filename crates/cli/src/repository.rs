// SPDX-License-Identifier: AGPL-3.0-or-later
//! The commands that work with a repository's files: claim, backup, history,
//! restore.

use std::error::Error;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use bakkit_agent::{
    AccountClient, Catalog, Change, Connection, EmptyRoot, FetchError, PendingClaim, ReadLease,
    RepositoryIdentity, SkipReason, back_up_directory, restore_tree,
};
use bakkit_core::{OsRandom, RecoverySecret, Repository};
use bakkit_protocol::{AccountState, Credential, Role, Scope};

use crate::access::{Outcome, account_binding, connect, open_for_reading, recover_with_words};
use crate::arguments::Arguments;
use crate::state::StateDirectory;
use crate::utc::utc_or_dash;

/// Claims the account for a new repository. The recovery words are the only
/// thing on standard output, so a script can keep them without parsing.
/// They are written before the claim is sent: from the moment the server
/// may have made the claim, they must not exist in this process alone.
pub fn claim(arguments: &Arguments, server_url: &str) -> Outcome {
    let state = StateDirectory::given(arguments.state.as_deref())?;
    let client = connect(arguments, server_url)?;
    let account = client.lookup(&arguments.alias)?;
    let recovery = RecoverySecret::generate(&mut OsRandom);
    let pending = PendingClaim::prepare(&account, &recovery, &mut OsRandom)?;
    // Before the claim is sent: an answer that gets lost must not leave a
    // claimed account whose device key exists nowhere, or one in a
    // directory that does not say which account the key is for. The tie
    // comes after the key: a directory whose key is refused here, perhaps
    // another account's from before the tie, is not tied to this one.
    let binding = account_binding(&client, &account.account_id.0);
    state.ensure_account(&binding)?;
    state.store_device_seed(&pending.device_seed)?;
    let tied_now = state.bind_account(&binding).inspect_err(|_| {
        // Nothing was sent: the key is no one's and leaves room for the
        // next attempt.
        let _ = state.discard_device_seed();
    })?;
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
            eprintln!("The claim was refused. The words above open nothing.");
            let unbound = if tied_now {
                state.unbind_account()
            } else {
                Ok(())
            };
            for cleanup in [state.discard_device_seed(), unbound] {
                if let Err(problem) = cleanup {
                    eprintln!("{problem}");
                }
            }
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
    let state = StateDirectory::given(arguments.state.as_deref())?;
    let device = Credential::from_seed(Role::Device, &*state.device_seed()?);
    if !Path::new(directory).is_dir() {
        return Err(format!("{directory} is not a directory").into());
    }
    let client = connect(arguments, server_url)?;
    let recovered = recover_with_words(arguments, &client)?;
    let binding = account_binding(&client, recovered.account_id.as_bytes());
    state.ensure_account(&binding)?;
    let repository = Repository::new(
        recovered.account_id,
        recovered.repository_id,
        &recovered.secrets,
    );
    if recovered.state == AccountState::ClosurePending {
        return Err(
            "the account's closure is pending and backups have stopped; \
             `bakkit cancel-closure` takes the closure back"
                .into(),
        );
    }
    let mut connection = Connection::open(&client, recovered.account_id, &device, Scope::Backup)
        .map_err(|error| -> Box<dyn Error> {
            if error.is_refusal("KEY_NOT_AUTHORIZED") {
                "the server does not accept this device's key: it was revoked, by the owner \
                 or by a closure of the account, or never enrolled; `bakkit enroll` with the \
                 words gives this device a key the server takes"
                    .into()
            } else {
                error.into()
            }
        })?;
    // Only now that the server took the key: a directory from before the
    // tie is not given to an account its key is not in.
    state.bind_account(&binding)?;
    let root_id = state.root_for(Path::new(directory))?;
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
            // The path is last: it is the one column that may hold a tab.
            println!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{what}\t{size}\t{path}",
                version.commit_seq,
                version.received_at,
                version.root_id,
                version.file_id,
                version.version_id,
                version.state,
                utc_or_dash(version.eligible_at),
            );
        }
        Ok(())
    })
}

fn catalog_up_to(
    connection: &mut Connection<'_>,
    repository: &Repository,
    as_of: Option<u64>,
) -> Result<Catalog, Box<dyn Error>> {
    let catalog = Catalog::load(connection, repository)?;
    if let (Some(as_of), Some(last)) = (as_of, catalog.last_commit_seq())
        && as_of > last
    {
        return Err(format!("--as-of {as_of} is after the last commit, {last}").into());
    }
    Ok(catalog)
}

pub fn restore(arguments: &Arguments, server_url: &str, directory: &str) -> Outcome {
    let as_of = arguments.as_of;
    open_for_reading(arguments, server_url, |connection, repository| {
        // Before the versions are listed, so that what is listed is what
        // the lease covers.
        let lease = ReadLease::open(connection).ok();
        let catalog = match catalog_up_to(connection, repository, as_of) {
            Ok(catalog) => catalog,
            Err(error) => {
                if let Some(lease) = lease {
                    lease.release(connection);
                }
                return Err(error);
            }
        };
        let report = restore_tree(
            connection,
            repository,
            &catalog,
            as_of,
            Path::new(directory),
            lease,
        )?;
        println!("files_restored: {}", report.files_restored);
        println!("bytes_restored: {}", report.bytes_restored);
        if report.unprotected {
            eprintln!(
                "the server gave no read lease for the whole restore: a version whose removal \
                 came due meanwhile may be among the files that were not restored"
            );
        }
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
