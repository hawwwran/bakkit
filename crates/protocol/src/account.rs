// SPDX-License-Identifier: AGPL-3.0-or-later
//! JSON bodies of the account, session and device routes (ADR 0008,
//! section 7). Binary values travel as lowercase hex of an exact length.

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::hex::{self, Hex, HexBytes};
use crate::signing::{Role, Scope};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    Unclaimed,
    Active,
    /// Backups and device sessions have stopped; reading and cancelling work.
    ClosurePending,
    /// The closure's delay is over and the data is being removed. Nothing
    /// can be read or cancelled.
    Purging,
    /// Removed. The alias stays taken until the server's administrator
    /// resets the claim.
    Closed,
}

impl fmt::Display for AccountState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unclaimed => "unclaimed",
            Self::Active => "active",
            Self::ClosurePending => "closure_pending",
            Self::Purging => "purging",
            Self::Closed => "closed",
        })
    }
}

/// What the public lookup says about an alias.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AccountInfo {
    pub account_id: Hex<16>,
    pub epoch: u64,
    pub state: AccountState,
    pub repository_id: Option<Hex<16>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaimRequest {
    pub epoch: u64,
    pub repository_id: Hex<16>,
    pub idempotency_id: Hex<16>,
    pub management_public_key: Hex<32>,
    pub read_public_key: Hex<32>,
    pub device_public_key: Hex<32>,
    pub envelope: HexBytes,
    pub signatures: ClaimSignatures,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaimSignatures {
    pub management: Hex<64>,
    pub read: Hex<64>,
    pub device: Hex<64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ClaimResponse {
    pub account_id: Hex<16>,
    pub repository_id: Hex<16>,
    pub epoch: u64,
    pub generation: u64,
    pub device_key_id: Hex<16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EnvelopeResponse {
    pub account_id: Hex<16>,
    pub repository_id: Hex<16>,
    pub epoch: u64,
    pub envelope: HexBytes,
}

/// What a challenge is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "purpose", rename_all = "lowercase")]
pub enum ChallengePurpose {
    Session { scope: Scope },
    Operation,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChallengeRequest {
    pub key_id: Hex<16>,
    #[serde(flatten)]
    pub purpose: ChallengePurpose,
}

/// A challenge with everything the client signs and cannot know by itself.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChallengeResponse {
    pub challenge_id: Hex<16>,
    pub nonce: Hex<32>,
    pub expires_at: i64,
    pub repository_id: Hex<16>,
    pub epoch: u64,
    pub generation: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionRequest {
    pub challenge_id: Hex<16>,
    pub signature: Hex<64>,
}

#[derive(Debug, Deserialize)]
pub struct SessionResponse {
    pub token: SessionToken,
    pub scope: Scope,
    pub expires_at: i64,
}

/// A bearer token. It is a secret for as long as it is valid, so it does not
/// print and is erased when dropped.
pub struct SessionToken(Zeroizing<[u8; 32]>);

impl SessionToken {
    /// The value of the `Authorization` header.
    pub fn authorization(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("Bearer {}", hex::encode(&self.0[..])))
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken(redacted)")
    }
}

impl<'de> Deserialize<'de> for SessionToken {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Hex::<32>::deserialize(deserializer).map(|token| Self(Zeroizing::new(token.0)))
    }
}

/// What a session token stands for, as the server sees it now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SessionInfo {
    pub account_id: Hex<16>,
    pub repository_id: Hex<16>,
    pub account_state: AccountState,
    pub generation: u64,
    pub key_id: Hex<16>,
    pub role: Role,
    pub scope: Scope,
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceList {
    pub generation: u64,
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Device {
    pub key_id: Hex<16>,
    pub state: DeviceState,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceState {
    Active,
    Revoked,
}

/// The proof every management operation carries, with the one value some
/// operations add to it.
#[derive(Debug, Clone, Serialize)]
pub struct OperationRequest {
    pub challenge_id: Hex<16>,
    pub generation: u64,
    pub signature: Hex<64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_public_key: Option<Hex<32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletion_protection_days: Option<u32>,
}

/// The account's generation after an operation, with what the operation made.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OperationResponse {
    pub generation: u64,
    pub device_key_id: Option<Hex<16>>,
    pub state: Option<AccountState>,
    /// With a scheduled closure: when the server may begin to remove the
    /// account, Unix seconds of its clock.
    #[serde(default)]
    pub eligible_at: Option<i64>,
}

/// The body of every refusal: a stable code and nothing about the server.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorCode,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ErrorCode {
    pub code: String,
    /// With `QUOTA_EXCEEDED`: what the refused plan would have reserved.
    #[serde(default)]
    pub required_bytes: Option<u64>,
    /// With `QUOTA_EXCEEDED`: what the account may still reserve.
    #[serde(default)]
    pub available_bytes: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_requests_have_the_shape_the_server_reads() {
        let session = ChallengeRequest {
            key_id: Hex([0xab; 16]),
            purpose: ChallengePurpose::Session {
                scope: Scope::Backup,
            },
        };
        assert_eq!(
            serde_json::to_value(&session).unwrap(),
            serde_json::json!({"key_id": "ab".repeat(16), "purpose": "session", "scope": "backup"})
        );
        let operation = ChallengeRequest {
            key_id: Hex([0xab; 16]),
            purpose: ChallengePurpose::Operation,
        };
        assert_eq!(
            serde_json::to_value(&operation).unwrap(),
            serde_json::json!({"key_id": "ab".repeat(16), "purpose": "operation"})
        );
    }

    #[test]
    fn an_operation_request_carries_only_what_its_operation_needs() {
        let request = OperationRequest {
            challenge_id: Hex([1; 16]),
            generation: 7,
            signature: Hex([2; 64]),
            device_public_key: None,
            deletion_protection_days: Some(30),
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["deletion_protection_days"], 30);
        assert!(value.get("device_public_key").is_none());
    }

    #[test]
    fn a_session_token_does_not_print() {
        let response: SessionResponse = serde_json::from_value(serde_json::json!({
            "token": "5a".repeat(32), "scope": "read", "expires_at": 1,
        }))
        .unwrap();
        assert!(!format!("{response:?}").contains("5a5a"));
        assert_eq!(
            *response.token.authorization(),
            format!("Bearer {}", "5a".repeat(32))
        );
    }

    #[test]
    fn account_states_and_roles_use_the_server_names() {
        let info: AccountInfo = serde_json::from_value(serde_json::json!({
            "account_id": "00".repeat(16), "epoch": 2, "state": "closure_pending", "repository_id": null,
        }))
        .unwrap();
        assert_eq!(info.state, AccountState::ClosurePending);
        assert_eq!(
            serde_json::from_str::<Role>("\"management\"").unwrap(),
            Role::Management
        );
        for (word, state) in [
            ("unclaimed", AccountState::Unclaimed),
            ("active", AccountState::Active),
            ("closure_pending", AccountState::ClosurePending),
            ("purging", AccountState::Purging),
            ("closed", AccountState::Closed),
        ] {
            assert_eq!(
                serde_json::from_str::<AccountState>(&format!("\"{word}\"")).unwrap(),
                state
            );
            assert_eq!(state.to_string(), word);
        }
        assert!(serde_json::from_str::<AccountState>("\"deleted\"").is_err());
    }
}
