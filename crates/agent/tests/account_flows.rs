// SPDX-License-Identifier: AGPL-3.0-or-later
//! The account flows against a running Bakkit server: real HTTP, real PHP,
//! real SQL. Ignored by default because they need the development stack;
//! `scripts/verify` runs them with `BAKKIT_TEST_SERVER` set. Every test
//! claims its own account (dev/config.dev.php lists them), so a stack serves
//! one run; the verifier starts a fresh one each time.

use std::sync::{Arc, Barrier};

use bakkit_agent::{
    AccountClient, FetchError, LoopbackHttp, PendingClaim, RecoverError, ServerUrl,
    envelope_credentials, fetch_capabilities, recover,
};
use bakkit_core::{AccountId, EnvelopeError, OsRandom, RecoverySecret, Repository, RepositoryId};
use bakkit_protocol::{
    AccountState, ChallengeBinding, ChallengePurpose, ChallengeRequest, ChallengeResponse,
    Credential, DeviceState, Hex, Role, Scope, ServerId, SessionRequest,
};
use serde_json::{Value, json};

fn server() -> ServerUrl {
    let url = std::env::var("BAKKIT_TEST_SERVER")
        .expect("BAKKIT_TEST_SERVER names the development stack");
    ServerUrl::parse(&url, LoopbackHttp::Allow).unwrap()
}

fn client() -> AccountClient {
    AccountClient::new(server(), server_id())
}

fn server_id() -> ServerId {
    fetch_capabilities(&server())
        .unwrap()
        .server_id
        .parse()
        .unwrap()
}

/// Claims the unclaimed account behind `alias` the way a new installation does.
fn claim(alias: &str) -> (RecoverySecret, PendingClaim) {
    let client = client();
    let account = client.lookup(alias).unwrap();
    assert_eq!(
        account.state,
        AccountState::Unclaimed,
        "account {alias:?} was used by an earlier run"
    );
    let recovery = RecoverySecret::generate(&mut OsRandom);
    let pending = PendingClaim::prepare(&account, &recovery, &mut OsRandom).unwrap();
    let claimed = client.submit_claim(&pending).unwrap();
    assert_eq!(
        claimed.device_key_id.0,
        *pending.device().key_id().as_bytes()
    );
    (recovery, pending)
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

fn post(url: &str, body: &impl serde::Serialize) -> (u16, Value) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent.post(url).send_json(body).unwrap();
    (
        response.status().as_u16(),
        response.body_mut().read_json().unwrap(),
    )
}

/// A01: twenty installations claim one account at the same moment.
#[test]
#[ignore = "needs the development stack"]
fn twenty_concurrent_claims_have_one_winner() {
    let account = client().lookup("race").unwrap();
    assert_eq!(account.state, AccountState::Unclaimed);
    // Prepared one after the other: each derives a key with 64 MiB.
    let claims: Vec<PendingClaim> = (0..20)
        .map(|_| {
            PendingClaim::prepare(
                &account,
                &RecoverySecret::generate(&mut OsRandom),
                &mut OsRandom,
            )
            .unwrap()
        })
        .collect();

    let start = Arc::new(Barrier::new(claims.len()));
    let outcomes: Vec<(PendingClaim, Result<_, FetchError>)> = claims
        .into_iter()
        .map(|pending| {
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                let client = client();
                start.wait();
                let outcome = client.submit_claim(&pending);
                (pending, outcome)
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();

    let (winners, losers): (Vec<_>, Vec<_>) = outcomes
        .into_iter()
        .partition(|(_, outcome)| outcome.is_ok());
    assert_eq!(winners.len(), 1, "exactly one claim wins");
    assert_eq!(losers.len(), 19);
    for (_, outcome) in &losers {
        assert!(
            outcome
                .as_ref()
                .unwrap_err()
                .is_refusal("ACCOUNT_ALREADY_CLAIMED"),
            "{outcome:?}"
        );
    }

    let (winner, first_answer) = &winners[0];
    let retry = client().submit_claim(winner).unwrap();
    assert_eq!(
        &retry,
        first_answer.as_ref().unwrap(),
        "a retry gets the first answer"
    );
    assert_eq!(retry.repository_id.0, *winner.repository_id.as_bytes());

    let now = client().lookup("race").unwrap();
    assert_eq!(now.state, AccountState::Active);
    assert_eq!(now.repository_id, Some(retry.repository_id));
    // Only the winner's keys exist: a loser's device gets no challenge.
    assert_refused(
        client().open_session(winner.account_id, &losers[0].0.device(), Scope::Backup),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    client()
        .open_session(winner.account_id, &winner.device(), Scope::Backup)
        .unwrap();
}

/// A03 and A04: one challenge answered twenty times at once opens one
/// session, and a signature made for another server opens none.
#[test]
#[ignore = "needs the development stack"]
fn a_challenge_opens_one_session_however_often_it_is_answered() {
    let (_, pending) = claim("replay");
    let device = pending.device();
    let sessions_url = server().endpoint(&format!("accounts/{}/sessions", pending.account_id));
    let challenges_url = server().endpoint(&format!("accounts/{}/challenges", pending.account_id));
    let challenge = |scope: Scope| -> (ChallengeBinding, ChallengeResponse) {
        let request = ChallengeRequest {
            key_id: Hex(*device.key_id().as_bytes()),
            purpose: ChallengePurpose::Session { scope },
        };
        let (status, body) = post(&challenges_url, &request);
        assert_eq!(status, 201, "{body}");
        let challenge: ChallengeResponse = serde_json::from_value(body).unwrap();
        let binding = ChallengeBinding {
            server_id: server_id(),
            account_id: pending.account_id,
            repository_id: pending.repository_id,
            epoch: challenge.epoch,
            key_id: device.key_id(),
            challenge_id: challenge.challenge_id.0,
            nonce: challenge.nonce.0,
            expires_at: challenge.expires_at,
        };
        (binding, challenge)
    };

    let (binding, issued) = challenge(Scope::Backup);
    let request = SessionRequest {
        challenge_id: issued.challenge_id,
        signature: Hex(device.sign(&binding.session(Scope::Backup))),
    };
    let start = Arc::new(Barrier::new(20));
    let statuses: Vec<u16> = (0..20)
        .map(|_| {
            let (start, url, request) = (Arc::clone(&start), sessions_url.clone(), request.clone());
            std::thread::spawn(move || {
                start.wait();
                post(&url, &request).0
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert_eq!(
        statuses.iter().filter(|status| **status == 201).count(),
        1,
        "{statuses:?}"
    );
    assert_eq!(
        statuses.iter().filter(|status| **status == 401).count(),
        19,
        "{statuses:?}"
    );

    // The same client code with another audience: correct bytes, wrong server.
    let elsewhere = AccountClient::new(server(), ServerId::from_bytes([0x42; 16]));
    assert_refused(
        elsewhere.open_session(pending.account_id, &device, Scope::Read),
        401,
        "AUTHENTICATION_FAILED",
    );
    // A signature for the read scope does not answer a backup challenge.
    let (binding, issued) = challenge(Scope::Backup);
    let wrong_scope = SessionRequest {
        challenge_id: issued.challenge_id,
        signature: Hex(device.sign(&binding.session(Scope::Read))),
    };
    assert_eq!(post(&sessions_url, &wrong_scope).0, 401);
    // And the genuine exchange still works afterwards.
    let session = client()
        .open_session(pending.account_id, &device, Scope::Backup)
        .unwrap();
    assert_eq!(client().session_info(&session).unwrap().role, Role::Device);
}

/// A13 (and the account half of C08): the device is gone, the words remain.
#[test]
#[ignore = "needs the development stack"]
fn recovery_words_alone_replace_a_lost_device() {
    let (recovery, original) = claim("recovery");
    let lost_device = original.device();
    let (chunk_id, blob) = Repository::new(
        original.account_id,
        original.repository_id,
        &original.secrets,
    )
    .seal_chunk(b"written before the device was lost")
    .unwrap();
    let words = recovery.words().join(" ");
    drop((recovery, original));

    // A new machine: a client, the alias and the words typed in.
    let client = client();
    let recovered = recover(&client, "recovery", &RecoverySecret::parse(&words).unwrap()).unwrap();
    let repository = Repository::new(
        recovered.account_id,
        recovered.repository_id,
        &recovered.secrets,
    );
    assert_eq!(
        repository.open_chunk(chunk_id, &blob).unwrap(),
        b"written before the device was lost"
    );

    let (management, read) = envelope_credentials(&recovered.secrets);
    let session = client
        .open_session(recovered.account_id, &read, Scope::Read)
        .unwrap();
    let devices = client.devices(&session).unwrap().devices;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].key_id.0, *lost_device.key_id().as_bytes());

    let mut seed = [0; 32];
    bakkit_core::RandomSource::fill(&mut OsRandom, &mut seed);
    let replacement = Credential::from_seed(Role::Device, &seed);
    let enrolled = client
        .enroll_device(recovered.account_id, &management, replacement.public_key())
        .unwrap();
    assert_eq!(
        enrolled.device_key_id.unwrap().0,
        *replacement.key_id().as_bytes()
    );
    let backup = client
        .open_session(recovered.account_id, &replacement, Scope::Backup)
        .unwrap();

    let still_valid = client
        .open_session(recovered.account_id, &lost_device, Scope::Backup)
        .unwrap();
    client
        .revoke_device(recovered.account_id, &management, lost_device.key_id())
        .unwrap();
    assert_refused(
        client.session_info(&still_valid),
        401,
        "AUTHENTICATION_FAILED",
    );
    assert_refused(
        client.open_session(recovered.account_id, &lost_device, Scope::Read),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    assert_eq!(client.session_info(&backup).unwrap().scope, Scope::Backup);
    let states: Vec<DeviceState> = client
        .devices(&session)
        .unwrap()
        .devices
        .iter()
        .map(|device| device.state)
        .collect();
    assert_eq!(
        states
            .iter()
            .filter(|state| **state == DeviceState::Active)
            .count(),
        1
    );
    assert_eq!(states.len(), 2);

    // Other words open nothing and start nothing.
    let stranger = RecoverySecret::generate(&mut OsRandom);
    assert!(matches!(
        recover(&client, "recovery", &stranger),
        Err(RecoverError::Envelope(EnvelopeError::Authentication))
    ));
    let account = client.lookup("recovery").unwrap();
    let takeover = PendingClaim::prepare(&account, &stranger, &mut OsRandom).unwrap();
    assert_refused(
        client.submit_claim(&takeover),
        409,
        "ACCOUNT_ALREADY_CLAIMED",
    );
    assert_eq!(client.lookup("recovery").unwrap(), account);
    // The read credential cannot do what management does.
    assert_refused(
        client.enroll_device(recovered.account_id, &read, replacement.public_key()),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    assert_refused(
        client.open_session(recovered.account_id, &read, Scope::Backup),
        403,
        "KEY_NOT_AUTHORIZED",
    );
}

/// A14: pending closure stops the device at once; reading and cancelling go on.
#[test]
#[ignore = "needs the development stack"]
fn pending_closure_stops_devices_and_the_recovery_identity_can_cancel() {
    let (_, pending) = claim("closure");
    let client = client();
    let (management, read) = envelope_credentials(&pending.secrets);
    let device = pending.device();
    let device_session = client
        .open_session(pending.account_id, &device, Scope::Backup)
        .unwrap();
    let days = fetch_capabilities(&server())
        .unwrap()
        .policy
        .deletion_protection_days;

    assert_refused(
        client.schedule_closure(pending.account_id, &management, days + 1),
        409,
        "POLICY_MISMATCH",
    );
    let scheduled = client
        .schedule_closure(pending.account_id, &management, days)
        .unwrap();
    assert_eq!(scheduled.state, Some(AccountState::ClosurePending));
    assert_eq!(
        client.lookup("closure").unwrap().state,
        AccountState::ClosurePending
    );

    assert_refused(
        client.session_info(&device_session),
        401,
        "AUTHENTICATION_FAILED",
    );
    assert_refused(
        client.open_session(pending.account_id, &device, Scope::Backup),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    assert_refused(
        client.enroll_device(pending.account_id, &management, [9; 32]),
        409,
        "ACCOUNT_STATE_FORBIDS",
    );
    let read_session = client
        .open_session(pending.account_id, &read, Scope::Read)
        .unwrap();
    assert_eq!(
        client.session_info(&read_session).unwrap().account_state,
        AccountState::ClosurePending
    );
    assert!(
        !client
            .envelope(pending.account_id)
            .unwrap()
            .envelope
            .0
            .is_empty()
    );

    let cancelled = client
        .cancel_closure(pending.account_id, &management)
        .unwrap();
    assert_eq!(cancelled.state, Some(AccountState::Active));
    assert_refused(
        client.open_session(pending.account_id, &device, Scope::Backup),
        403,
        "KEY_NOT_AUTHORIZED",
    );
    let returning = Credential::from_seed(Role::Device, &[0x5e; 32]);
    client
        .enroll_device(pending.account_id, &management, returning.public_key())
        .unwrap();
    client
        .open_session(pending.account_id, &returning, Scope::Backup)
        .unwrap();
}

/// A07, first half: the single account of a server is claimed under the
/// empty alias. What the second half needs is written to the state file.
#[test]
#[ignore = "needs the development stack and runs before the rename"]
fn rename_before_the_owner_claims_under_the_empty_alias() {
    let (recovery, pending) = claim("");
    let (chunk_id, blob) =
        Repository::new(pending.account_id, pending.repository_id, &pending.secrets)
            .seal_chunk(b"backed up before the rename")
            .unwrap();
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    // Dummy credentials of a throwaway stack; nothing here protects real data.
    let state = json!({
        "words": recovery.words().join(" "),
        "account_id": pending.account_id.to_string(),
        "repository_id": pending.repository_id.to_string(),
        "device_seed": hex(&pending.device_seed[..]),
        "chunk_id": chunk_id.to_string(),
        "blob": hex(&blob),
    });
    std::fs::write(state_file(), state.to_string()).unwrap();
}

/// A07, second half: the administrator renamed the account to `moje` and
/// added `karel`. Identity, envelope and data are what they were.
#[test]
#[ignore = "needs the development stack and runs after the rename"]
fn rename_after_the_account_keeps_its_identity_and_data() {
    let state: Value =
        serde_json::from_str(&std::fs::read_to_string(state_file()).unwrap()).unwrap();
    let text = |name: &str| state[name].as_str().unwrap().to_owned();
    let unhex = |name: &str| -> Vec<u8> {
        let digits = text(name);
        (0..digits.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap())
            .collect()
    };
    let client = client();

    assert_refused(client.lookup(""), 404, "ACCOUNT_NOT_FOUND");
    let account = client.lookup("moje").unwrap();
    assert_eq!(account.account_id.to_string(), text("account_id"));
    assert_eq!(
        account.repository_id.unwrap().to_string(),
        text("repository_id")
    );
    assert_eq!(account.state, AccountState::Active);

    let recovered = recover(
        &client,
        "moje",
        &RecoverySecret::parse(&text("words")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        recovered.account_id,
        AccountId::from_bytes(unhex("account_id").try_into().unwrap())
    );
    assert_eq!(
        recovered.repository_id,
        RepositoryId::from_bytes(unhex("repository_id").try_into().unwrap())
    );
    let repository = Repository::new(
        recovered.account_id,
        recovered.repository_id,
        &recovered.secrets,
    );
    let chunk_id = bakkit_core::ChunkId::from_bytes(unhex("chunk_id").try_into().unwrap());
    assert_eq!(
        repository.open_chunk(chunk_id, &unhex("blob")).unwrap(),
        b"backed up before the rename"
    );

    // The device that claimed before the rename goes on working.
    let device = Credential::from_seed(Role::Device, &unhex("device_seed").try_into().unwrap());
    let session = client
        .open_session(recovered.account_id, &device, Scope::Backup)
        .unwrap();
    assert_eq!(
        client.session_info(&session).unwrap().key_id.0,
        *device.key_id().as_bytes()
    );

    let karel = client.lookup("karel").unwrap();
    assert_ne!(karel.account_id, account.account_id);
    assert_eq!(
        (karel.state, karel.repository_id),
        (AccountState::Unclaimed, None)
    );
    assert_refused(
        client.open_session(
            AccountId::from_bytes(karel.account_id.0),
            &device,
            Scope::Read,
        ),
        403,
        "KEY_NOT_AUTHORIZED",
    );
}

fn state_file() -> String {
    std::env::var("BAKKIT_TEST_STATE").expect("BAKKIT_TEST_STATE names a file for the rename test")
}
