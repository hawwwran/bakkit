// SPDX-License-Identifier: AGPL-3.0-or-later
//! A read lease held for the length of a restore (ADR 0010, section 5).
//!
//! A version that is pending stays readable until its deadline. A restore
//! that is reading it when the deadline passes would lose it half-way;
//! while a lease is open the server begins no removal in the repository.
//! The server bounds a lease: an hour unless renewed, three days at most.

use std::time::Duration;

use bakkit_protocol::{Hex, Lease};

use crate::connection::Connection;
use crate::http::{FetchError, Monotonic};

/// What became of a lease that was due for renewal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    Unbroken,
    /// The server no longer had the lease and gave a new one. Between the
    /// two it may have begun a removal: what was listed under the old lease
    /// is not certain to be there.
    Replaced,
}

pub struct ReadLease {
    lease_id: Hex<16>,
    /// Measured on this machine's monotonic clock from the lifetime the
    /// server named, so a wrong wall clock here does not matter.
    renew_at: Monotonic,
}

impl ReadLease {
    pub fn open(connection: &mut Connection<'_>) -> Result<Self, FetchError> {
        connection.open_lease().map(Self::of)
    }

    /// Renews the lease once half of its lifetime is over. Call it between
    /// files. A lease the server no longer has (it ran out, or reached its
    /// greatest age) is replaced by a new one.
    pub fn keep(&mut self, connection: &mut Connection<'_>) -> Result<Kept, FetchError> {
        if Monotonic::now() < self.renew_at {
            return Ok(Kept::Unbroken);
        }
        match connection.renew_lease(self.lease_id) {
            Ok(lease) => {
                *self = Self::of(lease);
                Ok(Kept::Unbroken)
            }
            Err(error) if error.is_refusal("LEASE_NOT_FOUND") => {
                *self = Self::open(connection)?;
                Ok(Kept::Replaced)
            }
            Err(error) => Err(error),
        }
    }

    /// Gives the lease back. A lease that is not released ends by itself.
    pub fn release(self, connection: &mut Connection<'_>) {
        let _ = connection.release_lease(self.lease_id);
    }

    fn of(lease: Lease) -> Self {
        Self {
            lease_id: lease.lease_id,
            renew_at: Monotonic::now().after(Duration::from_secs(lease.lifetime_seconds / 2)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use bakkit_core::AccountId;
    use bakkit_protocol::{Credential, Role, Scope, ServerId};

    use super::*;
    use crate::AccountClient;
    use crate::test_server::{Answer, account_route, serve, sign_in};

    fn lease(number: u8, lifetime_seconds: u64) -> Answer {
        let body = format!(
            r#"{{"lease_id":"{}","expires_at":4102444800,"lifetime_seconds":{lifetime_seconds}}}"#,
            format!("{number:02x}").repeat(16)
        );
        (201, body)
    }

    fn id(number: u8) -> String {
        format!("{number:02x}").repeat(16)
    }

    /// A server whose leases are numbered from one and last as long as
    /// `lifetimes` says, one entry per lease opened; every renewal gets
    /// `renewal`. Returns the lease requests it saw.
    fn serving(lifetimes: &[u64], renewal: Answer) -> (AccountClient, Arc<Mutex<Vec<String>>>) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let lifetimes = lifetimes.to_vec();
        let server = serve(move |request| {
            if let Some(answer) = sign_in(request) {
                return answer;
            }
            let route = account_route(request);
            let mut seen = seen.lock().unwrap();
            seen.push(route.clone());
            if route == "leases" {
                let opened = seen.iter().filter(|route| *route == "leases").count();
                lease(opened as u8, lifetimes[opened - 1])
            } else if route.ends_with("/renew") {
                renewal.clone()
            } else {
                (200, r#"{"released":true}"#.to_owned())
            }
        });
        let client = AccountClient::new(server, ServerId::from_bytes([1; 16]));
        (client, requests)
    }

    fn connect<'a>(client: &'a AccountClient, credential: &'a Credential) -> Connection<'a> {
        Connection::open(
            client,
            AccountId::from_bytes([7; 16]),
            credential,
            Scope::Read,
        )
        .unwrap()
    }

    #[test]
    fn a_lease_is_renewed_when_half_of_its_time_is_over_and_not_before() {
        // The first lease is due at once; its renewal lasts an hour.
        let (client, requests) = serving(&[0], lease(1, 3600));
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection = connect(&client, &credential);

        let mut held = ReadLease::open(&mut connection).unwrap();
        assert_eq!(held.keep(&mut connection).unwrap(), Kept::Unbroken);
        assert_eq!(held.keep(&mut connection).unwrap(), Kept::Unbroken);
        held.release(&mut connection);
        assert_eq!(
            *requests.lock().unwrap(),
            [
                "leases".to_owned(),
                format!("leases/{}/renew", id(1)),
                format!("leases/{}/release", id(1)),
            ]
        );
    }

    /// The server dropped the lease: it ran out, or it reached the age no
    /// renewal goes beyond. The restore goes on under a new one and is told
    /// that there was a gap.
    #[test]
    fn a_lease_the_server_no_longer_has_is_replaced_by_a_new_one() {
        let gone = (404, r#"{"error":{"code":"LEASE_NOT_FOUND"}}"#.to_owned());
        let (client, requests) = serving(&[0, 3600], gone);
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection = connect(&client, &credential);

        let mut held = ReadLease::open(&mut connection).unwrap();
        assert_eq!(held.keep(&mut connection).unwrap(), Kept::Replaced);
        assert_eq!(held.keep(&mut connection).unwrap(), Kept::Unbroken);
        held.release(&mut connection);
        assert_eq!(
            *requests.lock().unwrap(),
            [
                "leases".to_owned(),
                format!("leases/{}/renew", id(1)),
                "leases".to_owned(),
                format!("leases/{}/release", id(2)),
            ]
        );
    }

    #[test]
    fn a_renewal_refused_for_another_reason_is_an_error() {
        let refused = (403, r#"{"error":{"code":"KEY_NOT_AUTHORIZED"}}"#.to_owned());
        let (client, requests) = serving(&[0], refused);
        let credential = Credential::from_seed(Role::Read, &[3; 32]);
        let mut connection = connect(&client, &credential);

        let mut held = ReadLease::open(&mut connection).unwrap();
        let error = held.keep(&mut connection).unwrap_err();
        assert!(error.is_refusal("KEY_NOT_AUTHORIZED"), "{error:?}");
        assert_eq!(
            requests.lock().unwrap().len(),
            2,
            "no new lease was asked for"
        );
    }
}
