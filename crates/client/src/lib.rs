// SPDX-License-Identifier: AGPL-3.0-or-later
//! The client of the Bakkit server's API: accounts and their sessions, the
//! catalog of what is backed up, read leases, uploads.
//!
//! The background agent and the browser's recovery page are both built on
//! this crate, so that what one reads the other reads the same way. It
//! touches no file and no desktop service; the transport is the only part
//! that differs by target ([`http`]).

mod account_client;
mod account_setup;
mod catalog;
mod connection;
mod export;
mod http;
mod read_lease;
mod server_url;
#[cfg(any(test, feature = "test-server"))]
pub mod test_server;
mod upload;

pub use account_client::{AccountClient, Session};
pub use account_setup::{PendingClaim, RecoverError, Recovered, envelope_credentials, recover};
pub use catalog::{Catalog, CatalogError, CatalogVersion, Change, FileAt};
pub use connection::Connection;
pub use export::{
    ExportItem, ExportPlan, ExportReport, Exporter, INDEX_NAME, IndexHeader, LeftOut, Selection,
    Step, root_folder, state_label,
};
pub use http::{FetchError, fetch_capabilities};
pub use read_lease::{Kept, ReadLease};
pub use server_url::{LoopbackHttp, ServerUrl, ServerUrlError};
pub use upload::{RepositoryIdentity, Upload, UploadError, UploadSink, UploadStats};
