// SPDX-License-Identifier: AGPL-3.0-or-later
//! The commands about which devices may back up: the account's device keys,
//! enrolling this machine, and revoking one key
//! (`docs/adr/0008-accounts-keys-signed-messages-roles.md`, section 6).
//!
//! Each needs the recovery words. A device key alone can neither enroll
//! another key nor revoke one.

use std::collections::HashMap;
use std::error::Error;

use bakkit_agent::{Connection, FetchError, envelope_credentials};
use bakkit_core::{OsRandom, RandomSource};
use bakkit_protocol::{AccountState, Credential, DeviceState, Hex, KeyId, Role, Scope};
use zeroize::Zeroizing;

use crate::access::{
    Outcome, account_binding, as_owner, connect, open_for_reading, recover_with_words,
};
use crate::arguments::Arguments;
use crate::state::StateDirectory;

/// One line per device key, with what tells a stolen device from those at
/// hand: when it was enrolled and its versions in the history. Versions
/// the server has removed are not counted, and a backup that changed
/// nothing commits none, so a device that backed up long ago may show none.
pub fn devices(arguments: &Arguments, server_url: &str) -> Outcome {
    open_for_reading(arguments, server_url, |connection, _| {
        let list = connection.devices()?;
        let mut committed: HashMap<[u8; 16], (u64, u64, String)> = HashMap::new();
        for version in connection.all_versions()? {
            // In commit order, so the last one seen is the latest.
            let entry = committed.entry(version.key_id.0).or_default();
            *entry = (entry.0 + 1, version.commit_seq, version.received_at);
        }
        for device in list.devices {
            let (count, last_seq, last_at) = committed
                .remove(&device.key_id.0)
                .map_or((0, "-".to_owned(), "-".to_owned()), |(count, seq, at)| {
                    (count, seq.to_string(), at)
                });
            println!(
                "{}\t{}\t{}\t{count}\t{last_seq}\t{last_at}",
                device.key_id,
                match device.state {
                    DeviceState::Active => "active",
                    DeviceState::Revoked => "revoked",
                },
                device.created_at,
            );
        }
        Ok(())
    })
}

pub fn revoke_device(arguments: &Arguments, server_url: &str, key_id: &str) -> Outcome {
    let key_id: Hex<16> = key_id
        .parse()
        .map_err(|_| "a device key ID is 32 lowercase hex digits, as `bakkit devices` prints it")?;
    as_owner(arguments, server_url, |client, account_id, management| {
        client
            .revoke_device(account_id, management, KeyId::from_bytes(key_id.0))
            .map_err(explained)?;
        println!("device_key: {key_id}");
        println!("state: revoked");
        eprintln!("The server takes no backup and no read from this key any more. What it backed");
        eprintln!("up stays, and whoever holds the device can still decrypt what it read before.");
        Ok(())
    })
}

/// Lets the device of a state directory back up: a directory without a key
/// gets a new one, a key the server revoked is put aside for a new one, and
/// one the server takes already is left as it is.
pub fn enroll(arguments: &Arguments, server_url: &str) -> Outcome {
    let state = StateDirectory::given(arguments.state.as_deref())?;
    let client = connect(arguments, server_url)?;
    let recovered = recover_with_words(arguments, &client)?;
    match recovered.state {
        AccountState::Active => {}
        AccountState::ClosurePending => {
            return Err(
                "the account's closure is pending, and no device is enrolled while it \
                        is; `bakkit cancel-closure` takes the closure back"
                    .into(),
            );
        }
        other => {
            return Err(
                format!("the account is {other}; only an active one takes a device").into(),
            );
        }
    }
    let binding = account_binding(&client, recovered.account_id.as_bytes());
    let tied = state.ensure_account(&binding)?;
    let (management, read) = envelope_credentials(&recovered.secrets);
    let listed = Connection::open(&client, recovered.account_id, &read, Scope::Read)?.devices()?;
    let seed = match state.stored_device_seed()? {
        Some(seed) => {
            let key_id = Credential::from_seed(Role::Device, &seed).key_id();
            let known = listed
                .devices
                .iter()
                .find(|device| device.key_id.0 == *key_id.as_bytes());
            match known.map(|device| device.state) {
                Some(DeviceState::Active) => {
                    state.bind_account(&binding)?;
                    println!("device_key: {key_id}");
                    eprintln!("This device's key is enrolled already; it can back up.");
                    return Ok(());
                }
                // A directory from before the tie may hold another
                // account's key, which this one must neither take nor put
                // aside.
                _ if !tied => {
                    return Err(format!(
                        "this state directory's key {key_id} is not active in this account, and \
                         the directory, from before state directories named their account, does \
                         not say whose it is; enroll with another state directory"
                    )
                    .into());
                }
                Some(DeviceState::Revoked) => {
                    let retired = state.retire_device_seed(&key_id.to_string())?;
                    eprintln!(
                        "This device's key {key_id} was revoked; it is kept as {} and a new key is made.",
                        retired.display()
                    );
                    new_seed(&state)?
                }
                // Stored by an enrollment whose answer never came.
                None => seed,
            }
        }
        None => {
            state.bind_account(&binding)?;
            new_seed(&state)?
        }
    };
    let device = Credential::from_seed(Role::Device, &seed);
    client
        .enroll_device(recovered.account_id, &management, device.public_key())
        .map_err(explained)?;
    println!("device_key: {}", device.key_id());
    eprintln!("This device is enrolled and can back up.");
    Ok(())
}

/// Stored before the enrollment is sent: an answer that gets lost must not
/// leave an enrolled key that exists nowhere.
fn new_seed(state: &StateDirectory) -> Result<Zeroizing<[u8; 32]>, Box<dyn Error>> {
    let mut seed = Zeroizing::new([0; 32]);
    OsRandom.fill(&mut seed[..]);
    state.store_device_seed(&seed)?;
    Ok(seed)
}

/// The server's refusals of these operations, for someone at a terminal.
fn explained(error: FetchError) -> Box<dyn Error> {
    let FetchError::Refused { code, .. } = &error else {
        return error.into();
    };
    match code.as_str() {
        "DEVICE_NOT_FOUND" => {
            "the account has no active device with this key ID; `bakkit devices` lists them".into()
        }
        "TOO_MANY_DEVICES" => "the account has as many active devices as the server allows; \
                               revoke one first (`bakkit devices`, `bakkit revoke-device`)"
            .into(),
        "KEY_ALREADY_REGISTERED" => {
            "the server has this key already, perhaps from a copy of this state directory \
             meanwhile; `bakkit enroll` again says whether it can back up"
                .into()
        }
        "ACCOUNT_STATE_FORBIDS" => {
            "the account's state does not allow this; `bakkit status` shows it".into()
        }
        "STALE_STATE" => "the account changed while this ran; run it again".into(),
        _ => error.into(),
    }
}
