// SPDX-License-Identifier: AGPL-3.0-or-later
//! Background agent: filesystem watching, the encrypted spool, the durable
//! queue, scheduling and all HTTP to the Bakkit server. The desktop UI and the
//! CLI drive this crate; neither talks to the server on its own.

mod account_client;
mod account_setup;
mod activity;
pub mod agent;
mod backup_tree;
mod catalog;
mod commit_batch;
mod connection;
mod http;
mod read_lease;
mod restore_to_disk;
mod restore_tree;
mod server_url;
#[cfg(test)]
mod test_server;
mod tree_listing;
mod upload;

pub use account_client::{AccountClient, Session};
pub use account_setup::{PendingClaim, RecoverError, Recovered, envelope_credentials, recover};
pub use backup_tree::{BackupReport, BackupTreeError, EmptyRoot, back_up_directory};
pub use catalog::{Catalog, CatalogError, CatalogVersion, Change, FileAt};
pub use connection::Connection;
pub use http::{FetchError, fetch_capabilities};
pub use read_lease::{Kept, ReadLease};
pub use restore_to_disk::{RestoreToDiskError, restore_to_directory};
pub use restore_tree::{
    RestoreFailure, RestoreReport, RestoreTreeError, UnreadableFile, restore_tree,
};
pub use server_url::{LoopbackHttp, ServerUrl, ServerUrlError};
pub use tree_listing::{SkipReason, Skipped};
pub use upload::{RepositoryIdentity, Upload, UploadError, UploadSink, UploadStats};
