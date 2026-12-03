// SPDX-License-Identifier: AGPL-3.0-or-later
//! `fixtures/protocol/signed-messages-v1.json`: fixed keys and inputs with
//! the bytes this crate signs and its signatures. The PHP server's tests
//! build the same bytes with their own encoder and verify the signatures
//! with Sodium, so the two sides cannot drift apart unnoticed.
//!
//! `BAKKIT_WRITE_FIXTURES=1 cargo test -p bakkit-protocol --test signed_messages_fixture`
//! rewrites the file; a change of it is a change of the protocol.

use bakkit_core::{AccountId, RepositoryId};
use bakkit_protocol::{
    ChallengeBinding, Claim, Credential, KeyId, Operation, Role, Scope, ServerId,
};
use serde_json::{Value, json};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/protocol/signed-messages-v1.json"
);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Device => "device",
        Role::Read => "read",
        Role::Management => "management",
    }
}

fn fixture() -> Value {
    let server_id: ServerId = "srv_a0a1a2a3a4a5a6a7a8a9aaabacadaeaf".parse().unwrap();
    let account_id = AccountId::from_bytes([0xb0; 16]);
    let repository_id = RepositoryId::from_bytes([0xc0; 16]);
    let epoch = 3;
    let seeds = [
        (Role::Device, [0xd1; 32]),
        (Role::Read, [0xd2; 32]),
        (Role::Management, [0xd3; 32]),
    ];
    let credentials = seeds.map(|(role, seed)| Credential::from_seed(role, &seed));
    let [device, read, management] = &credentials;

    let envelope: Vec<u8> = (0..189u8).collect();
    let claim = Claim {
        server_id,
        account_id,
        epoch,
        repository_id,
        idempotency_id: [0xe0; 16],
        management_public_key: management.public_key(),
        read_public_key: read.public_key(),
        device_public_key: device.public_key(),
        envelope: &envelope,
    }
    .message();

    let binding = |credential: &Credential| ChallengeBinding {
        server_id,
        account_id,
        repository_id,
        epoch,
        key_id: credential.key_id(),
        challenge_id: [0xf0; 16],
        nonce: [0xf1; 32],
        expires_at: 1_800_000_000,
    };
    let sessions = [
        (device, Scope::Backup),
        (device, Scope::Read),
        (read, Scope::Read),
    ]
    .map(|(credential, scope)| {
        let message = binding(credential).session(scope);
        json!({
            "role": role_name(credential.role()),
            "scope": if scope == Scope::Backup { "backup" } else { "read" },
            "message": hex(message.as_bytes()),
            "signature": hex(&credential.sign(&message)),
        })
    });

    let new_device = Credential::from_seed(Role::Device, &[0xd4; 32]);
    let generation = 0x0001_0203_0405_0607_u64;
    let operations = [
        (
            "enroll_device",
            Operation::EnrollDevice {
                device_public_key: new_device.public_key(),
            },
            json!(hex(&new_device.public_key())),
        ),
        (
            "revoke_device",
            Operation::RevokeDevice {
                device_key_id: device.key_id(),
            },
            json!(device.key_id().to_string()),
        ),
        (
            "schedule_closure",
            Operation::ScheduleClosure {
                deletion_protection_days: 30,
            },
            json!(30),
        ),
        ("cancel_closure", Operation::CancelClosure, Value::Null),
    ]
    .map(|(name, operation, target)| {
        let message = binding(management).operation(generation, &operation);
        json!({
            "operation": name,
            "target": target,
            "message": hex(message.as_bytes()),
            "signature": hex(&management.sign(&message)),
        })
    });

    json!({
        "note": "Public test data. Written by crates/protocol/tests/signed_messages_fixture.rs.",
        "server_id": server_id.to_string(),
        "account_id": account_id.to_string(),
        "repository_id": repository_id.to_string(),
        "epoch": epoch,
        "keys": seeds.iter().zip(&credentials).map(|((role, seed), credential)| json!({
            "role": role_name(*role),
            "seed": hex(seed),
            "public_key": hex(&credential.public_key()),
            "key_id": KeyId::of(*role, &credential.public_key()).to_string(),
        })).collect::<Vec<_>>(),
        "claim": {
            "idempotency_id": hex(&[0xe0; 16]),
            "envelope": hex(&envelope),
            "message": hex(claim.as_bytes()),
            "signatures": {
                "management": hex(&management.sign(&claim)),
                "read": hex(&read.sign(&claim)),
                "device": hex(&device.sign(&claim)),
            },
        },
        "challenge": {
            "challenge_id": hex(&[0xf0; 16]),
            "nonce": hex(&[0xf1; 32]),
            "expires_at": 1_800_000_000,
        },
        "sessions": sessions,
        "generation": generation,
        "operations": operations,
    })
}

#[test]
fn signed_messages_match_the_shared_fixture() {
    let current = serde_json::to_string_pretty(&fixture()).unwrap() + "\n";
    if std::env::var_os("BAKKIT_WRITE_FIXTURES").is_some() {
        std::fs::write(FIXTURE, &current).unwrap();
    }
    let committed = std::fs::read_to_string(FIXTURE).expect("the fixture file exists");
    assert_eq!(
        current, committed,
        "the signed bytes changed: that is a protocol change"
    );
}
