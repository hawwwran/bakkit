// SPDX-License-Identifier: AGPL-3.0-or-later
//! An authenticated connection to one account's repository: the session,
//! opened again when the server stops accepting it, and the upload and read
//! routes of `docs/adr/0009-uploads-commits-storage-quota.md`.
//!
//! A session lasts fifteen minutes and a backup can take hours. Every route
//! here is safe to send twice (a plan repeats its answer, a stored object is
//! reported stored, a commit returns its first answer), so a request that
//! met an expired session, a dropped connection or an object the server is
//! just removing is simply sent again.

use std::time::Duration;

use bakkit_core::{AccountId, ObjectId, SealedObject};
use bakkit_protocol::{
    CommitRequest, CommitResponse, Credential, DeviceList, EventsPage, Hex, Lease, LifecycleEvent,
    LifecycleStatus, MAX_OBJECT_BYTES, PlanRequest, PlanResponse, Scope, StoredObjectResponse,
    Usage, VersionRecord, VersionsPage,
};
use serde::{Deserialize, Serialize};

use crate::account_client::{AccountClient, Session};
use crate::http::{FetchError, pause};

/// How often a request is sent again after the connection failed, the
/// server answered with an error of its own (5xx) or an object was busy.
const RETRIES: u32 = 2;
const RETRY_PAUSE: Duration = Duration::from_millis(500);
/// A page of 1000 versions is about a third of this.
const VERSIONS_BODY_LIMIT: u64 = 1024 * 1024;

#[derive(Serialize)]
struct NoParameters {}

pub struct Connection<'a> {
    accounts: &'a AccountClient,
    credential: &'a Credential,
    session: Session,
}

impl<'a> Connection<'a> {
    /// Opens a session of `scope` with `credential`: a device key for
    /// backup, the read key from the recovery envelope for restore.
    pub fn open(
        accounts: &'a AccountClient,
        account_id: AccountId,
        credential: &'a Credential,
        scope: Scope,
    ) -> Result<Self, FetchError> {
        Ok(Self {
            accounts,
            credential,
            session: accounts.open_session(account_id, credential, scope)?,
        })
    }

    /// Goes on with a session opened earlier. One that the server no
    /// longer accepts is replaced at the first request.
    pub fn resume(
        accounts: &'a AccountClient,
        credential: &'a Credential,
        session: Session,
    ) -> Self {
        Self {
            accounts,
            credential,
            session,
        }
    }

    /// The session, for [`Self::resume`].
    pub fn into_session(self) -> Session {
        self.session
    }

    pub fn account_id(&self) -> AccountId {
        self.session.account_id
    }

    pub(crate) fn accounts(&self) -> &'a AccountClient {
        self.accounts
    }

    pub(crate) fn credential(&self) -> &'a Credential {
        self.credential
    }

    /// Every committed version of the repository, in commit order.
    pub fn all_versions(&mut self) -> Result<Vec<VersionRecord>, FetchError> {
        let mut versions: Vec<VersionRecord> = Vec::new();
        loop {
            let after = versions.last().map_or(0, |version| version.commit_seq);
            let page: VersionsPage = self.send(|accounts, session| {
                accounts.transport().get_up_to(
                    &format!(
                        "{}?after={after}",
                        accounts.account_endpoint(session.account_id, "versions")
                    ),
                    session.token(),
                    VERSIONS_BODY_LIMIT,
                )
            })?;
            // A page that does not move forward would loop for ever.
            let advances = page
                .versions
                .iter()
                .try_fold(after, |last, version| {
                    (version.commit_seq > last).then_some(version.commit_seq)
                })
                .is_some();
            if !advances || (page.more && page.versions.is_empty()) {
                return Err(FetchError::Status(502));
            }
            versions.extend(page.versions);
            if !page.more {
                return Ok(versions);
            }
        }
    }

    /// The ciphertext of one object. Not verified here: the caller opens it
    /// with the repository's keys, which is the verification.
    pub fn object(&mut self, id: ObjectId) -> Result<Vec<u8>, FetchError> {
        self.send(|accounts, session| {
            accounts.transport().get_bytes(
                &accounts.account_endpoint(session.account_id, &object_route(id)),
                session.token(),
                MAX_OBJECT_BYTES as u64,
            )
        })
    }

    pub fn usage(&mut self) -> Result<Usage, FetchError> {
        self.get("usage")
    }

    /// The account's device keys, the revoked ones among them.
    pub fn devices(&mut self) -> Result<DeviceList, FetchError> {
        self.get("devices")
    }

    /// What is retained, pending and held, the deadlines and the policy.
    pub fn lifecycle(&mut self) -> Result<LifecycleStatus, FetchError> {
        self.get("lifecycle")
    }

    /// What happened to the account's data after the event `after`, oldest
    /// first. Zero asks for everything the server still has.
    pub fn events_after(&mut self, mut after: u64) -> Result<Vec<LifecycleEvent>, FetchError> {
        let mut events: Vec<LifecycleEvent> = Vec::new();
        loop {
            let page: EventsPage = self.get(&format!("events?after={after}"))?;
            let last = page.events.last().map_or(after, |event| event.event_id);
            // A page that does not move forward would loop for ever.
            if page.more && last <= after {
                return Err(FetchError::Status(502));
            }
            after = last;
            events.extend(page.events);
            if !page.more {
                return Ok(events);
            }
        }
    }

    /// A request for a lease that is sent twice opens two. The second one
    /// ends by itself within the hour.
    pub(crate) fn open_lease(&mut self) -> Result<Lease, FetchError> {
        self.post("leases", &NoParameters {})
    }

    pub(crate) fn renew_lease(&mut self, lease_id: Hex<16>) -> Result<Lease, FetchError> {
        self.post(&format!("leases/{lease_id}/renew"), &NoParameters {})
    }

    pub(crate) fn release_lease(&mut self, lease_id: Hex<16>) -> Result<(), FetchError> {
        #[derive(Deserialize)]
        struct Released {}
        self.post::<Released>(&format!("leases/{lease_id}/release"), &NoParameters {})
            .map(drop)
    }

    pub(crate) fn plan(
        &mut self,
        upload_id: &[u8; 16],
        request: &PlanRequest,
    ) -> Result<PlanResponse, FetchError> {
        self.post(&upload_route(upload_id, "plan"), request)
    }

    pub(crate) fn store_object(
        &mut self,
        upload_id: &[u8; 16],
        object: &SealedObject,
    ) -> Result<StoredObjectResponse, FetchError> {
        let route = upload_route(upload_id, &object_route(object.id));
        self.send(|accounts, session| {
            accounts.transport().post_bytes(
                &accounts.account_endpoint(session.account_id, &route),
                session.token(),
                &object.blob,
            )
        })
    }

    pub(crate) fn commit(
        &mut self,
        upload_id: &[u8; 16],
        request: &CommitRequest,
    ) -> Result<CommitResponse, FetchError> {
        self.post(&upload_route(upload_id, "commit"), request)
    }

    pub(crate) fn abort(&mut self, upload_id: &[u8; 16]) -> Result<(), FetchError> {
        #[derive(Deserialize)]
        struct Aborted {}
        self.post::<Aborted>(&upload_route(upload_id, "abort"), &NoParameters {})
            .map(drop)
    }

    fn get<T: serde::de::DeserializeOwned>(&mut self, route: &str) -> Result<T, FetchError> {
        self.send(|accounts, session| {
            accounts.transport().get(
                &accounts.account_endpoint(session.account_id, route),
                Some(session.token()),
            )
        })
    }

    fn post<T: serde::de::DeserializeOwned>(
        &mut self,
        route: &str,
        body: &impl serde::Serialize,
    ) -> Result<T, FetchError> {
        self.send(|accounts, session| {
            accounts.transport().post_with_session(
                &accounts.account_endpoint(session.account_id, route),
                session.token(),
                body,
            )
        })
    }

    /// Sends one request, again with a new session when this one is no
    /// longer accepted, and again after a failure that may pass.
    fn send<T>(
        &mut self,
        request: impl Fn(&AccountClient, &Session) -> Result<T, FetchError>,
    ) -> Result<T, FetchError> {
        let mut renewed = false;
        let mut retries = 0;
        loop {
            let error = match request(self.accounts, &self.session) {
                Ok(answer) => return Ok(answer),
                Err(error) => error,
            };
            match error.status() {
                Some(401) if !renewed => {
                    renewed = true;
                    self.session = self.accounts.open_session(
                        self.session.account_id,
                        self.credential,
                        self.session.scope,
                    )?;
                }
                None | Some(500 | 502 | 503 | 504) if retries < RETRIES && may_pass(&error) => {
                    retries += 1;
                    pause(RETRY_PAUSE * retries);
                }
                // The server is removing an orphan of this ID, which takes
                // it a moment; then the ID is free again.
                Some(409) if retries < RETRIES && error.is_refusal("OBJECT_BUSY") => {
                    retries += 1;
                    pause(RETRY_PAUSE * retries);
                }
                _ => return Err(error),
            }
        }
    }
}

/// A failure of the connection or of the server itself, as opposed to an
/// answer that will be the same next time.
fn may_pass(error: &FetchError) -> bool {
    matches!(
        error,
        FetchError::Transport(_) | FetchError::Status(_) | FetchError::Refused { .. }
    )
}

fn upload_route(upload_id: &[u8; 16], rest: &str) -> String {
    let id: String = upload_id.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("uploads/{id}/{rest}")
}

fn object_route(id: ObjectId) -> String {
    let hex: String = id
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("objects/{}/{hex}", id.object_type() as u8)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use bakkit_protocol::{Role, ServerId};

    use super::*;
    use crate::test_server::{Answer, serve};

    /// A server that issues a new token with every session and answers the
    /// usage route from a script, one entry per request with a valid token.
    #[derive(Default)]
    struct Script {
        sessions: u8,
        usage_requests: u32,
        /// Tokens the server stopped accepting, by the byte they repeat.
        expired: Vec<u8>,
        usage_answers: Vec<Answer>,
    }

    fn refusal(status: u16, code: &str) -> Answer {
        (status, format!(r#"{{"error":{{"code":"{code}"}}}}"#))
    }

    fn usage(stored_bytes: u64) -> Answer {
        let body =
            format!(r#"{{"quota_bytes":1000,"stored_bytes":{stored_bytes},"reserved_bytes":0}}"#);
        (200, body)
    }

    fn scripted(script: Script) -> (AccountClient, Arc<Mutex<Script>>) {
        let script = Arc::new(Mutex::new(script));
        let shared = Arc::clone(&script);
        let server = serve(move |request| {
            let mut script = shared.lock().unwrap();
            let request_line = request.lines().next().unwrap_or_default();
            if request_line.contains("/challenges ") {
                let body = format!(
                    r#"{{"challenge_id":"{}","nonce":"{}","expires_at":4102444800,"repository_id":"{}","epoch":1,"generation":1}}"#,
                    "c1".repeat(16),
                    "d2".repeat(32),
                    "e3".repeat(16),
                );
                (200, body)
            } else if request_line.contains("/sessions ") {
                script.sessions += 1;
                let token = format!("{:02x}", script.sessions).repeat(32);
                let body =
                    format!(r#"{{"token":"{token}","scope":"read","expires_at":4102444800}}"#);
                (200, body)
            } else if request_line.contains("/usage ") {
                script.usage_requests += 1;
                let lowercase = request.to_lowercase();
                let expired = script.expired.iter().any(|byte| {
                    lowercase.contains(&format!(
                        "authorization: bearer {}",
                        format!("{byte:02x}").repeat(32)
                    ))
                });
                if expired {
                    refusal(401, "SESSION_INVALID")
                } else {
                    script.usage_answers.remove(0)
                }
            } else {
                refusal(404, "NOT_FOUND")
            }
        });
        let client = AccountClient::new(server, ServerId::from_bytes([1; 16]));
        (client, script)
    }

    fn open<'a>(client: &'a AccountClient, credential: &'a Credential) -> Connection<'a> {
        let account_id = AccountId::from_bytes([7; 16]);
        Connection::open(client, account_id, credential, Scope::Read).unwrap()
    }

    #[test]
    fn an_expired_session_is_opened_again_and_the_request_repeated() {
        let (client, script) = scripted(Script {
            usage_answers: vec![usage(1), usage(2)],
            ..Script::default()
        });
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection = open(&client, &credential);
        assert_eq!(connection.usage().unwrap().stored_bytes, 1);

        script.lock().unwrap().expired.push(1);
        assert_eq!(connection.usage().unwrap().stored_bytes, 2);
        let script = script.lock().unwrap();
        assert_eq!(script.sessions, 2);
        assert_eq!(script.usage_requests, 3);
    }

    /// A key the server no longer accepts gets new sessions refused, or
    /// sessions that do not work: either way the request must not go round
    /// for ever.
    #[test]
    fn a_session_that_stays_refused_is_renewed_once() {
        let (client, script) = scripted(Script::default());
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection = open(&client, &credential);
        script.lock().unwrap().expired.extend([1, 2, 3]);

        let error = connection.usage().unwrap_err();
        assert!(error.is_refusal("SESSION_INVALID"), "{error:?}");
        let script = script.lock().unwrap();
        assert_eq!(script.sessions, 2);
        assert_eq!(script.usage_requests, 2);
    }

    /// The answer begins and the connection ends before all of it came,
    /// for a JSON body and for an object's bytes.
    #[test]
    fn an_answer_cut_off_in_the_middle_is_asked_for_again() {
        use std::sync::atomic::{AtomicU32, Ordering};

        use crate::test_server::{response, serve_raw};

        let requests = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&requests);
        let whole = r#"{"quota_bytes":1000,"stored_bytes":7,"reserved_bytes":0}"#;
        let server = serve_raw(move |request| {
            let line = request.lines().next().unwrap_or_default();
            if line.contains("/challenges ") {
                let body = format!(
                    r#"{{"challenge_id":"{}","nonce":"{}","expires_at":4102444800,"repository_id":"{}","epoch":1,"generation":1}}"#,
                    "c1".repeat(16),
                    "d2".repeat(32),
                    "e3".repeat(16),
                );
                response(200, body.len(), &body)
            } else if line.contains("/sessions ") {
                let body = format!(
                    r#"{{"token":"{}","scope":"read","expires_at":4102444800}}"#,
                    "5a".repeat(32)
                );
                response(200, body.len(), &body)
            } else if counter.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
                response(200, whole.len(), &whole[..20])
            } else {
                response(200, whole.len(), whole)
            }
        });
        let client = AccountClient::new(server, ServerId::from_bytes([1; 16]));
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection = open(&client, &credential);

        assert_eq!(connection.usage().unwrap().stored_bytes, 7);
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        let object = connection
            .object(ObjectId::Manifest(bakkit_core::ManifestId::from_bytes(
                [9; 16],
            )))
            .unwrap();
        assert_eq!(object, whole.as_bytes());
        assert_eq!(requests.load(Ordering::SeqCst), 4);
    }

    fn event(event_id: u64) -> String {
        format!(
            r#"{{"event_id":{event_id},"kind":"removal_requested","reason":"requested","version_id":"{}","version_count":1,"eligible_at":9,"created_at":8}}"#,
            "ab".repeat(16)
        )
    }

    /// Serves the event list from `pages`, by the `after` a request names.
    fn serving_events(pages: Vec<(u64, Vec<u64>, bool)>) -> AccountClient {
        use crate::test_server::{account_route, sign_in};

        let server = serve(move |request| {
            if let Some(answer) = sign_in(request) {
                return answer;
            }
            let route = account_route(request);
            let Some((_, events, more)) = pages
                .iter()
                .find(|(after, ..)| route == format!("events?after={after}"))
            else {
                return refusal(404, "NOT_FOUND");
            };
            let events: Vec<String> = events.iter().copied().map(event).collect();
            let body = format!(r#"{{"events":[{}],"more":{more}}}"#, events.join(","));
            (200, body)
        });
        AccountClient::new(server, ServerId::from_bytes([1; 16]))
    }

    #[test]
    fn events_are_read_page_after_page_from_the_last_one_seen() {
        let client = serving_events(vec![(4, vec![5, 6], true), (6, vec![9], false)]);
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection = open(&client, &credential);

        let events = connection.events_after(4).unwrap();
        let numbers: Vec<u64> = events.iter().map(|event| event.event_id).collect();
        assert_eq!(numbers, [5, 6, 9]);
        assert_eq!(events[0].kind, "removal_requested");
        assert_eq!(events[0].version_id, Some(Hex([0xab; 16])));
    }

    #[test]
    fn an_event_list_that_does_not_move_forward_is_an_error() {
        for pages in [
            vec![(0, vec![], true)],
            vec![(0, vec![3], true), (3, vec![3], true)],
        ] {
            let client = serving_events(pages);
            let credential = Credential::from_seed(Role::Read, &[3; 32]);
            let mut connection = open(&client, &credential);
            let outcome = connection.events_after(0);
            assert!(
                matches!(outcome, Err(FetchError::Status(502))),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn a_failing_server_is_asked_again_and_a_refusal_is_final() {
        let (client, script) = scripted(Script {
            usage_answers: vec![
                refusal(503, "MAINTENANCE"),
                (502, "not json".into()),
                usage(5),
                refusal(409, "OBJECT_BUSY"),
                usage(6),
                refusal(409, "UPLOAD_CLOSED"),
                refusal(507, "STORAGE_UNAVAILABLE"),
                refusal(500, "INTERNAL"),
                refusal(500, "INTERNAL"),
                refusal(500, "INTERNAL"),
            ],
            ..Script::default()
        });
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection = open(&client, &credential);

        assert_eq!(connection.usage().unwrap().stored_bytes, 5);
        assert_eq!(script.lock().unwrap().usage_requests, 3);

        // An object that is being removed is free a moment later.
        assert_eq!(connection.usage().unwrap().stored_bytes, 6);
        assert_eq!(script.lock().unwrap().usage_requests, 5);

        assert!(connection.usage().unwrap_err().is_refusal("UPLOAD_CLOSED"));
        assert_eq!(script.lock().unwrap().usage_requests, 6);
        let full = connection.usage().unwrap_err();
        assert!(full.is_refusal("STORAGE_UNAVAILABLE"), "{full:?}");
        assert_eq!(script.lock().unwrap().usage_requests, 7);

        assert!(connection.usage().unwrap_err().is_refusal("INTERNAL"));
        let script = script.lock().unwrap();
        assert_eq!(script.usage_requests, 10, "one request and two retries");
        assert_eq!(script.sessions, 1);
    }
}
