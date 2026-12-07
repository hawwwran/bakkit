// SPDX-License-Identifier: AGPL-3.0-or-later
//! How a command gets to an account: the server's address, the alias and
//! the recovery words.
//!
//! Recovery words are read from standard input and never taken as an
//! argument, where the process list and the shell history would keep them.

use std::error::Error;
use std::io::{self, Read};

use bakkit_agent::{
    AccountClient, Connection, LoopbackHttp, Recovered, ServerUrl, envelope_credentials,
    fetch_capabilities, recover,
};
use bakkit_core::{AccountId, REPOSITORY_FORMAT_VERSION, RecoverySecret, Repository};
use bakkit_protocol::{Credential, Hex, Scope};
use zeroize::Zeroizing;

use crate::arguments::Arguments;

pub type Outcome = Result<(), Box<dyn Error>>;

pub fn connect(arguments: &Arguments, server_url: &str) -> Result<AccountClient, Box<dyn Error>> {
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

/// What ties a state directory to one account: the server's and the
/// account's IDs.
pub fn account_binding(client: &AccountClient, account_id: &[u8; 16]) -> String {
    format!("{} {}", client.server_id(), Hex(*account_id))
}

/// The repository behind the alias, opened with the words on standard input.
pub fn recover_with_words(
    arguments: &Arguments,
    client: &AccountClient,
) -> Result<Recovered, Box<dyn Error>> {
    let mut input = Zeroizing::new(String::new());
    io::stdin().read_to_string(&mut input)?;
    Ok(recover(
        client,
        &arguments.alias,
        &RecoverySecret::parse(&input)?,
    )?)
}

/// Opens the repository with the recovery words alone: no state directory,
/// no device key. What an empty machine can do.
pub fn open_for_reading<T>(
    arguments: &Arguments,
    server_url: &str,
    read: impl FnOnce(&mut Connection<'_>, &Repository) -> Result<T, Box<dyn Error>>,
) -> Result<T, Box<dyn Error>> {
    let client = connect(arguments, server_url)?;
    let recovered = recover_with_words(arguments, &client)?;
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

/// Runs one of the owner's operations with the management key from the
/// recovery envelope. Like reading, it needs the words and nothing else.
pub fn as_owner<T>(
    arguments: &Arguments,
    server_url: &str,
    operate: impl FnOnce(&AccountClient, AccountId, &Credential) -> Result<T, Box<dyn Error>>,
) -> Result<T, Box<dyn Error>> {
    let client = connect(arguments, server_url)?;
    let recovered = recover_with_words(arguments, &client)?;
    let (management, _) = envelope_credentials(&recovered.secrets);
    operate(&client, recovered.account_id, &management)
}
