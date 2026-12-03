// SPDX-License-Identifier: AGPL-3.0-or-later
//! `bakkit`: test and emergency command line on the same core and agent code
//! the desktop application uses.

use std::process::ExitCode;

use std::time::Instant;

use bakkit_agent::{LoopbackHttp, ServerUrl, fetch_capabilities};
use bakkit_core::{
    AccountId, EnvelopeBinding, KdfParams, OsRandom, REPOSITORY_FORMAT_VERSION, RecoverySecret,
    RepositoryId, RepositorySecrets, open_envelope, seal_envelope,
};

const USAGE: &str = "\
Usage:
  bakkit capabilities [--allow-loopback-http] <server-url>
      Read what a Bakkit server offers and check that this build can use it.
  bakkit measure-kdf
      Time the recovery key derivation on this machine.
  bakkit --version";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let outcome = match arguments.as_slice() {
        ["--version"] => {
            println!("bakkit {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["capabilities", url] => capabilities(url, LoopbackHttp::Refuse),
        ["capabilities", "--allow-loopback-http", url] => capabilities(url, LoopbackHttp::Allow),
        ["measure-kdf"] => measure_kdf(),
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
