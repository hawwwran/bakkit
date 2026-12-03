// SPDX-License-Identifier: AGPL-3.0-or-later
//! Background agent: filesystem watching, the encrypted spool, the durable
//! queue, scheduling and all HTTP to the Bakkit server. The desktop UI and the
//! CLI drive this crate; neither talks to the server on its own.

mod http;
mod restore_to_disk;
mod server_url;

pub use http::{FetchError, fetch_capabilities};
pub use restore_to_disk::{RestoreToDiskError, restore_to_directory};
pub use server_url::{LoopbackHttp, ServerUrl, ServerUrlError};
