// SPDX-License-Identifier: AGPL-3.0-or-later
//! `bakkit`: test and emergency command line on the same core and agent code
//! the desktop application uses.

use std::process::ExitCode;

use bakkit_agent::{LoopbackHttp, ServerUrl, fetch_capabilities};
use bakkit_core::REPOSITORY_FORMAT_VERSION;

const USAGE: &str = "\
Usage:
  bakkit capabilities [--allow-loopback-http] <server-url>
      Read what a Bakkit server offers and check that this build can use it.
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
