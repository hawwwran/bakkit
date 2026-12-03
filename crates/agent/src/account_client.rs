// SPDX-License-Identifier: AGPL-3.0-or-later
//! The account, session and device routes of one server (ADR 0008).
//!
//! Each method is one exchange with the server: ask for a challenge where
//! one is needed, sign exactly what the server will verify, send it. Which
//! key may do what is the server's decision; this client never retries with
//! another key or scope.

use bakkit_core::{AccountId, RepositoryId};
use bakkit_protocol::{
    AccountInfo, ChallengeBinding, ChallengePurpose, ChallengeRequest, ChallengeResponse, Claim,
    ClaimRequest, ClaimResponse, ClaimSignatures, Credential, DeviceList, EnvelopeResponse, Hex,
    HexBytes, KeyId, Operation, OperationRequest, OperationResponse, Scope, ServerId, SessionInfo,
    SessionRequest, SessionResponse, SessionToken, VersionLifecycle,
};
use serde::de::DeserializeOwned;

use crate::http::{FetchError, Transport};
use crate::{PendingClaim, ServerUrl};

pub struct AccountClient {
    server: ServerUrl,
    server_id: ServerId,
    transport: Transport,
}

/// A session token with the account it belongs to.
#[derive(Debug)]
pub struct Session {
    pub account_id: AccountId,
    pub scope: Scope,
    /// Unix seconds.
    pub expires_at: i64,
    token: SessionToken,
}

impl AccountClient {
    /// `server_id` is the audience of every signature: it comes from the
    /// server's capabilities, read before any secret is used.
    pub fn new(server: ServerUrl, server_id: ServerId) -> Self {
        Self {
            server,
            server_id,
            transport: Transport::new(),
        }
    }

    /// The account behind an alias. The empty alias is the single account of
    /// a server that names none.
    pub fn lookup(&self, alias: &str) -> Result<AccountInfo, FetchError> {
        // Aliases are lowercase letters, digits and hyphens; nothing else
        // goes into the query string unescaped.
        let valid = alias.len() <= 32
            && alias
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if !valid {
            return Err(FetchError::InvalidAlias);
        }
        self.transport.get(
            &format!("{}?alias={alias}", self.server.endpoint("accounts")),
            None,
        )
    }

    /// Sends a prepared claim. Sending the same one again is a retry and
    /// gets the first answer; the caller has stored `pending` before the
    /// first call, so a lost answer cannot cost the keys.
    pub fn submit_claim(&self, pending: &PendingClaim) -> Result<ClaimResponse, FetchError> {
        let [management, read, device] = pending.credentials();
        let message = Claim {
            server_id: self.server_id,
            account_id: pending.account_id,
            epoch: pending.epoch,
            repository_id: pending.repository_id,
            idempotency_id: pending.idempotency_id,
            management_public_key: management.public_key(),
            read_public_key: read.public_key(),
            device_public_key: device.public_key(),
            envelope: &pending.envelope,
        }
        .message();
        let request = ClaimRequest {
            epoch: pending.epoch,
            repository_id: Hex(*pending.repository_id.as_bytes()),
            idempotency_id: Hex(pending.idempotency_id),
            management_public_key: Hex(management.public_key()),
            read_public_key: Hex(read.public_key()),
            device_public_key: Hex(device.public_key()),
            envelope: HexBytes(pending.envelope.clone()),
            signatures: ClaimSignatures {
                management: Hex(management.sign(&message)),
                read: Hex(read.sign(&message)),
                device: Hex(device.sign(&message)),
            },
        };
        self.transport.post(
            &self.account_endpoint(pending.account_id, "claim"),
            &request,
        )
    }

    /// The recovery envelope of the account's current repository. Public by
    /// design: only the recovery words open it.
    pub fn envelope(&self, account_id: AccountId) -> Result<EnvelopeResponse, FetchError> {
        self.transport
            .get(&self.account_endpoint(account_id, "envelope"), None)
    }

    pub fn open_session(
        &self,
        account_id: AccountId,
        credential: &Credential,
        scope: Scope,
    ) -> Result<Session, FetchError> {
        let (binding, challenge) =
            self.challenge(account_id, credential, ChallengePurpose::Session { scope })?;
        let request = SessionRequest {
            challenge_id: challenge.challenge_id,
            signature: Hex(credential.sign(&binding.session(scope))),
        };
        let response: SessionResponse = self
            .transport
            .post(&self.account_endpoint(account_id, "sessions"), &request)?;
        Ok(Session {
            account_id,
            scope: response.scope,
            expires_at: response.expires_at,
            token: response.token,
        })
    }

    pub fn session_info(&self, session: &Session) -> Result<SessionInfo, FetchError> {
        self.transport.get(
            &self.account_endpoint(session.account_id, "session"),
            Some(&session.token),
        )
    }

    pub fn devices(&self, session: &Session) -> Result<DeviceList, FetchError> {
        self.transport.get(
            &self.account_endpoint(session.account_id, "devices"),
            Some(&session.token),
        )
    }

    /// Lets a new device key back up into the repository.
    pub fn enroll_device(
        &self,
        account_id: AccountId,
        management: &Credential,
        device_public_key: [u8; 32],
    ) -> Result<OperationResponse, FetchError> {
        self.operate(
            account_id,
            management,
            Operation::EnrollDevice { device_public_key },
            "devices".to_owned(),
        )
    }

    pub fn revoke_device(
        &self,
        account_id: AccountId,
        management: &Credential,
        device_key_id: KeyId,
    ) -> Result<OperationResponse, FetchError> {
        self.operate(
            account_id,
            management,
            Operation::RevokeDevice { device_key_id },
            format!("devices/{device_key_id}/revoke"),
        )
    }

    /// Stops backups at once and starts the server's deletion-protection
    /// delay. `deletion_protection_days` is what the user was shown and
    /// agreed to; the server refuses a value that is not its own.
    pub fn schedule_closure(
        &self,
        account_id: AccountId,
        management: &Credential,
        deletion_protection_days: u32,
    ) -> Result<OperationResponse, FetchError> {
        self.operate(
            account_id,
            management,
            Operation::ScheduleClosure {
                deletion_protection_days,
            },
            "closure/schedule".to_owned(),
        )
    }

    pub fn cancel_closure(
        &self,
        account_id: AccountId,
        management: &Credential,
    ) -> Result<OperationResponse, FetchError> {
        self.operate(
            account_id,
            management,
            Operation::CancelClosure,
            "closure/cancel".to_owned(),
        )
    }

    /// Starts the server's deletion-protection delay for one version. The
    /// version stays readable and can be recalled until the deadline in the
    /// answer. Asking again changes nothing.
    pub fn schedule_removal(
        &self,
        account_id: AccountId,
        management: &Credential,
        version_id: Hex<16>,
    ) -> Result<VersionLifecycle, FetchError> {
        self.operate(
            account_id,
            management,
            Operation::ScheduleRemoval {
                version_id: version_id.0,
            },
            format!("versions/{version_id}/removal"),
        )
    }

    /// Takes a pending version out of removal. It is held until
    /// [`Self::release_hold`]. Refused with `TOO_LATE` once the server has
    /// begun to remove it.
    pub fn recall_version(
        &self,
        account_id: AccountId,
        management: &Credential,
        version_id: Hex<16>,
    ) -> Result<VersionLifecycle, FetchError> {
        self.operate(
            account_id,
            management,
            Operation::RecallVersion {
                version_id: version_id.0,
            },
            format!("versions/{version_id}/recall"),
        )
    }

    /// Ends a hold. The version is normal history again when the retention
    /// policy keeps it, and starts a full delay otherwise.
    pub fn release_hold(
        &self,
        account_id: AccountId,
        management: &Credential,
        version_id: Hex<16>,
    ) -> Result<VersionLifecycle, FetchError> {
        self.operate(
            account_id,
            management,
            Operation::ReleaseHold {
                version_id: version_id.0,
            },
            format!("versions/{version_id}/release"),
        )
    }

    /// One management operation: a fresh challenge, a signature over this
    /// operation on the account state the challenge reported, one request.
    fn operate<T: DeserializeOwned>(
        &self,
        account_id: AccountId,
        management: &Credential,
        operation: Operation,
        route: String,
    ) -> Result<T, FetchError> {
        let (binding, challenge) =
            self.challenge(account_id, management, ChallengePurpose::Operation)?;
        let request = OperationRequest {
            challenge_id: challenge.challenge_id,
            generation: challenge.generation,
            signature: Hex(management.sign(&binding.operation(challenge.generation, &operation))),
            device_public_key: match operation {
                Operation::EnrollDevice { device_public_key } => Some(Hex(device_public_key)),
                _ => None,
            },
            deletion_protection_days: match operation {
                Operation::ScheduleClosure {
                    deletion_protection_days,
                } => Some(deletion_protection_days),
                _ => None,
            },
        };
        self.transport
            .post(&self.account_endpoint(account_id, &route), &request)
    }

    fn challenge(
        &self,
        account_id: AccountId,
        credential: &Credential,
        purpose: ChallengePurpose,
    ) -> Result<(ChallengeBinding, ChallengeResponse), FetchError> {
        let request = ChallengeRequest {
            key_id: Hex(*credential.key_id().as_bytes()),
            purpose,
        };
        let challenge: ChallengeResponse = self
            .transport
            .post(&self.account_endpoint(account_id, "challenges"), &request)?;
        let binding = ChallengeBinding {
            server_id: self.server_id,
            account_id,
            repository_id: RepositoryId::from_bytes(challenge.repository_id.0),
            epoch: challenge.epoch,
            key_id: credential.key_id(),
            challenge_id: challenge.challenge_id.0,
            nonce: challenge.nonce.0,
            expires_at: challenge.expires_at,
        };
        Ok((binding, challenge))
    }

    pub(crate) fn account_endpoint(&self, account_id: AccountId, route: &str) -> String {
        self.server
            .endpoint(&format!("accounts/{account_id}/{route}"))
    }

    pub fn server_id(&self) -> ServerId {
        self.server_id
    }

    pub(crate) fn transport(&self) -> &Transport {
        &self.transport
    }
}

impl Session {
    pub(crate) fn token(&self) -> &SessionToken {
        &self.token
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use bakkit_core::{OsRandom, RecoverySecret};
    use bakkit_protocol::{AccountState, Role};

    use super::*;
    use crate::LoopbackHttp;
    use crate::test_server::read_request;

    /// Answers every request with `status` and a `Location` on another
    /// origin, and keeps what it was sent.
    fn redirecting_server(status: u16, target: String) -> (ServerUrl, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let received = read_request(&mut stream);
                seen.lock().unwrap().push(received);
                let answer = format!(
                    "HTTP/1.1 {status} Redirect\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        (
            ServerUrl::parse(&url, LoopbackHttp::Allow).unwrap(),
            requests,
        )
    }

    /// Counts connections; a client that followed a redirect would show up here.
    fn other_origin() -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/v1/taken", listener.local_addr().unwrap());
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&connections);
        std::thread::spawn(move || {
            for _stream in listener.incoming() {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        });
        (url, connections)
    }

    /// A09: whatever kind of redirect the server answers with, neither a
    /// session token nor a signed request body goes to the other origin.
    #[test]
    fn no_token_and_no_signed_request_follows_a_redirect_to_another_origin() {
        let (elsewhere, connections) = other_origin();
        let account_id = AccountId::from_bytes([7; 16]);
        let account = AccountInfo {
            account_id: Hex([7; 16]),
            epoch: 1,
            state: AccountState::Unclaimed,
            repository_id: None,
        };
        let recovery = RecoverySecret::generate(&mut OsRandom);
        let pending = PendingClaim::prepare(&account, &recovery, &mut OsRandom).unwrap();
        let session = Session {
            account_id,
            scope: Scope::Read,
            expires_at: i64::MAX,
            token: serde_json::from_str(&format!("\"{}\"", "5a".repeat(32))).unwrap(),
        };
        let credential = Credential::from_seed(Role::Device, &[3; 32]);

        for status in [301, 302, 303, 307, 308] {
            let (server, requests) = redirecting_server(status, elsewhere.clone());
            let client = AccountClient::new(server, ServerId::from_bytes([1; 16]));

            let outcomes = [
                client.session_info(&session).map(drop),
                client.devices(&session).map(drop),
                client.submit_claim(&pending).map(drop),
                client
                    .open_session(account_id, &credential, Scope::Backup)
                    .map(drop),
                client.envelope(account_id).map(drop),
                client.lookup("").map(drop),
            ];
            for outcome in outcomes {
                let Err(FetchError::Redirected { location }) = outcome else {
                    panic!("HTTP {status}: expected a refused redirect, got {outcome:?}");
                };
                assert_eq!(location.as_deref(), Some(elsewhere.as_str()));
            }
            // The control: the first server did get the token, so the test
            // would notice a client that sent it on.
            let received = requests.lock().unwrap().join("\n").to_lowercase();
            assert!(received.contains(&format!("authorization: bearer {}", "5a".repeat(32))));
            assert!(received.contains("\"signatures\""));
        }
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            connections.load(Ordering::SeqCst),
            0,
            "a request reached the redirect target"
        );
    }

    #[test]
    fn an_alias_that_could_change_the_query_is_not_sent() {
        let (elsewhere, _) = other_origin();
        let (server, requests) = redirecting_server(307, elsewhere);
        let client = AccountClient::new(server, ServerId::from_bytes([1; 16]));
        for alias in ["a&b=c", "a b", "A", "a/b", "é", &"a".repeat(33)] {
            assert!(
                matches!(client.lookup(alias), Err(FetchError::InvalidAlias)),
                "{alias:?}"
            );
        }
        assert!(requests.lock().unwrap().is_empty());
    }
}
