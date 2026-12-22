// SPDX-License-Identifier: AGPL-3.0-or-later
//! The application's secret from the desktop's keyring, through the Secret
//! portal (`org.freedesktop.portal.Secret`). The portal hands every
//! application a secret of its own, derived from the user's keyring: with
//! the keyring unlocked nobody is asked anything, and with it locked the
//! desktop asks for the password.
//!
//! This is the only place a key of the device's vault comes from. There is
//! no other source to fall back to, by design: see ADR 0011, section 4.

use std::io::Read;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use ashpd::desktop::ResponseError;
use ashpd::desktop::secret::Secret;
use bakkit_agent::agent::{NoSecret, SecretSource};
use zeroize::Zeroizing;

/// How long the desktop may take to answer, a password prompt included.
/// Shorter than the 100 seconds a request waits for the agent's thread
/// (`REQUEST_PATIENCE` in the agent's host): the thread takes no request
/// while it asks.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long the secret may take to arrive once the portal said it is sent.
const DELIVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, Default)]
pub struct PortalSecret;

impl SecretSource for PortalSecret {
    fn secret(&self) -> Result<Zeroizing<Vec<u8>>, NoSecret> {
        // The bus connection is a socket of this runtime: it needs the I/O
        // driver, not only the timer.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| NoSecret::Unavailable(error.to_string()))?;
        let answer = runtime.block_on(async { tokio::time::timeout(PATIENCE, retrieve()).await });
        match answer {
            Ok(Ok(secret)) if !secret.is_empty() => Ok(secret),
            Ok(Ok(_)) => Err(NoSecret::Unavailable(
                "the Secret portal gave an empty secret".to_owned(),
            )),
            // The prompt was dismissed, or nobody answered it.
            Ok(Err(ashpd::Error::Response(ResponseError::Cancelled))) | Err(_) => {
                Err(NoSecret::Locked)
            }
            Ok(Err(error)) => Err(NoSecret::Unavailable(error.to_string())),
        }
    }
}

/// On a connection of its own. `ashpd::desktop::secret::retrieve` uses one
/// that the whole process shares and that is served by the runtime it was
/// made on: the runtime here ends with the answer, and every later request
/// of the process, for the secret or anything else, would wait in vain.
async fn retrieve() -> Result<Zeroizing<Vec<u8>>, ashpd::Error> {
    let connection = ashpd::zbus::Connection::session().await?;
    let portal = Secret::with_connection(connection).await?;
    let (mut ours, theirs) = UnixStream::pair()?;
    portal
        .retrieve(&theirs, Default::default())
        .await?
        .response()?;
    drop(theirs);
    ours.set_read_timeout(Some(DELIVERY))?;
    let mut secret = Zeroizing::new(Vec::with_capacity(64));
    ours.read_to_end(&mut secret)?;
    Ok(secret)
}
