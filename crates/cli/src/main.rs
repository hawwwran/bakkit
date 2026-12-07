// SPDX-License-Identifier: AGPL-3.0-or-later
//! `bakkit`: test and emergency command line on the same core and agent code
//! the desktop application uses.

mod access;
mod agent;
mod arguments;
mod devices;
mod lifecycle;
mod repository;
mod state;
mod utc;

use std::process::ExitCode;
use std::time::Instant;

use arguments::Arguments;

use bakkit_agent::{LoopbackHttp, ServerUrl, fetch_capabilities};
use bakkit_core::{
    AccountId, EnvelopeBinding, KdfParams, OsRandom, REPOSITORY_FORMAT_VERSION, RecoverySecret,
    RepositoryId, RepositorySecrets, open_envelope, seal_envelope,
};

const USAGE: &str = "\
Usage:
  bakkit capabilities <server-url>
      Read what a Bakkit server offers and check that this build can use it.
  bakkit claim --state <directory> <server-url>
      Claim the account for a new repository. Writes the device key into the
      state directory and prints the 24 recovery words, once, before it
      sends the claim; the exit status says whether the claim was made.
  bakkit enroll --state <directory> <server-url>
      Let this machine back up into an account it did not claim, or again
      after its key was revoked. A revoked key in the state directory is
      kept beside the new one as device-key.<key-id>.revoked.
  bakkit backup --state <directory> [--empty-is-deleted] <server-url> <directory>
      Back up a directory: new and changed files, and deletions. A directory
      that is empty while its last backup had files is taken for a drive
      that is not mounted, and no deletion is recorded, unless
      --empty-is-deleted says the files are gone.
  bakkit history <server-url>
      List every version: commit number, time, root, file, version ID,
      state (retained, pending or held), the time before which a pending
      version is not removed, kind, size, path.
  bakkit restore [--as-of <commit>] <server-url> <directory>
      Restore the files as they are now, or as they were after a commit,
      into a directory, one subdirectory per root. Replaces nothing.
  bakkit status <server-url>
      What the account keeps and what is on its way out: its state, the
      server's policy, how many versions are retained, pending and held,
      the next removal time and what the stored bytes are kept for.
  bakkit events [--after <event>] <server-url>
      List what happened to the account's data: event number, time, kind,
      reason, version ID, number of versions, removal time.
  bakkit remove-version <server-url> <version-id>
      Ask for the removal of one version. It stays readable for the
      server's deletion protection delay and can be recalled until then.
  bakkit recall <server-url> <version-id>
      Take a pending version out of removal and hold it.
  bakkit release <server-url> <version-id>
      End a hold. The version is normal history again if the server's
      retention policy keeps it, and starts a full delay otherwise.
  bakkit close-account --delay-days <days> <server-url>
      Stop all backups and start the removal of the whole account after
      the server's delay. <days> is that delay as `bakkit capabilities`
      shows it: the request states that you know it.
  bakkit cancel-closure <server-url>
      Take a pending closure back. Revoked device keys stay revoked.
  bakkit devices <server-url>
      List the account's device keys: key ID, state (active or revoked),
      when it was enrolled, how many of its versions are in the history,
      and the commit number and time of the last of them. Versions the
      server removed are not counted.
  bakkit revoke-device <server-url> <key-id>
      Revoke one device key at once: the server takes no backup and no read
      from it any more. What it backed up stays.
  bakkit measure-kdf
      Time the recovery key derivation on this machine.
  bakkit agent status
      How the background agent is doing: its state, the selected folders,
      what is waiting, what it has to tell. When no agent runs, what the
      last one left on disk.
  bakkit agent add-root <directory> | remove-root <directory>
      Select a folder for backup, or stop backing one up. Removing a
      folder removes nothing from the server.
  bakkit agent confirm-empty-root <directory>
      Say that a selected folder is empty because its files were deleted.
      Without that, an empty folder is taken for a drive that is missing.
  bakkit agent pause | resume | rescan | quit
  bakkit agent dismiss <issue-kind>
      Take a notice that was read out of the status.
  bakkit --version

The agent itself is `bakkit-desktop --background`, set up with
`bakkit-desktop --setup`; the agent commands read no recovery words.
Every other command but capabilities, claim and measure-kdf reads the recovery
words from standard input. Only claim, enroll and backup need a state
directory; the others work on a machine that has nothing but the words.
No command removes data at once: the server's delay is the least there is.
Times are the server's clock, in UTC.

Options:
  --alias <name>           the account's name on a server with several
  --allow-loopback-http    accept http:// to this machine (development)";

fn main() -> ExitCode {
    let arguments = match Arguments::parse(std::env::args().skip(1)) {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("error: {error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let positional: Vec<&str> = arguments.positional.iter().map(String::as_str).collect();
    let outcome = match (arguments.command.as_str(), positional.as_slice()) {
        ("--version", []) => {
            println!("bakkit {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ("capabilities", [url]) => capabilities(
            url,
            if arguments.allow_loopback_http {
                LoopbackHttp::Allow
            } else {
                LoopbackHttp::Refuse
            },
        ),
        ("claim", [url]) => repository::claim(&arguments, url),
        ("enroll", [url]) => devices::enroll(&arguments, url),
        ("devices", [url]) => devices::devices(&arguments, url),
        ("revoke-device", [url, key]) => devices::revoke_device(&arguments, url, key),
        ("backup", [url, directory]) => repository::backup(&arguments, url, directory),
        ("history", [url]) => repository::history(&arguments, url),
        ("restore", [url, directory]) => repository::restore(&arguments, url, directory),
        ("status", [url]) => lifecycle::status(&arguments, url),
        ("events", [url]) => lifecycle::events(&arguments, url),
        ("remove-version", [url, version]) => lifecycle::remove_version(&arguments, url, version),
        ("recall", [url, version]) => lifecycle::recall(&arguments, url, version),
        ("release", [url, version]) => lifecycle::release(&arguments, url, version),
        ("close-account", [url]) => lifecycle::close_account(&arguments, url),
        ("cancel-closure", [url]) => lifecycle::cancel_closure(&arguments, url),
        ("measure-kdf", []) => measure_kdf(),
        ("agent", command) => agent::agent(command),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn capabilities(url: &str, loopback_http: LoopbackHttp) -> Result<(), Box<dyn std::error::Error>> {
    let server = ServerUrl::parse(url, loopback_http)?;
    let capabilities = fetch_capabilities(&server)?;
    capabilities.check_compatible(REPOSITORY_FORMAT_VERSION)?;
    println!("server: {}", server.as_str());
    println!("server_id: {}", capabilities.server_id);
    println!("api_versions: {:?}", capabilities.api_versions);
    println!("repository_formats: {:?}", capabilities.repository_formats);
    println!(
        "signature_algorithms: {:?}",
        capabilities.signature_algorithms
    );
    println!(
        "deletion_protection_days: {}",
        capabilities.policy.deletion_protection_days
    );
    println!("compatible: yes");
    Ok(())
}

/// Opens a throwaway envelope sealed with the profile of new envelopes and
/// reports what that cost. The numbers go into the milestone evidence; a
/// profile change has to be argued against them.
fn measure_kdf() -> Result<(), Box<dyn std::error::Error>> {
    let params = KdfParams::RECOMMENDED;
    let mut random = OsRandom;
    let recovery = RecoverySecret::generate(&mut random);
    let secrets = RepositorySecrets::generate(&mut random);
    let binding = EnvelopeBinding {
        account_id: AccountId::from_bytes([0; 16]),
        repository_id: RepositoryId::from_bytes([0; 16]),
        epoch: 0,
    };
    let envelope = seal_envelope(&recovery, &binding, &secrets, params, &mut random)?;

    const RUNS: u32 = 5;
    let started = Instant::now();
    for _ in 0..RUNS {
        open_envelope(&recovery, &binding, &envelope)?;
    }
    let per_derivation = started.elapsed() / RUNS;

    println!(
        "profile: argon2id memory_kib={} iterations={} parallelism={}",
        params.memory_kib, params.iterations, params.parallelism
    );
    println!("kdf_ms: {}", per_derivation.as_millis());
    // VmHWM is the peak resident size of this process, in kB.
    let status = std::fs::read_to_string("/proc/self/status")?;
    let peak = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .ok_or("no VmHWM in /proc/self/status")?;
    println!(
        "peak_rss_kib: {}",
        peak.trim().trim_end_matches("kB").trim()
    );
    Ok(())
}
