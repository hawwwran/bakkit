// SPDX-License-Identifier: AGPL-3.0-or-later
//! Background agent: filesystem watching, the encrypted spool, the durable
//! queue, scheduling and all HTTP to the Bakkit server. The desktop UI and the
//! CLI drive this crate; neither talks to the server on its own.

mod activity;
pub mod agent;
mod backup_tree;
mod commit_batch;
mod restore_to_disk;
mod restore_tree;
mod tree_listing;

// The client of the server's API is a crate of its own, shared with the
// browser's recovery page. Whoever drives the agent gets it from here.
pub use bakkit_client::{
    AccountClient, Catalog, CatalogError, CatalogVersion, Change, Connection, FetchError, FileAt,
    Kept, LoopbackHttp, PendingClaim, ReadLease, RecoverError, Recovered, RepositoryIdentity,
    ServerUrl, ServerUrlError, Session, Upload, UploadError, UploadSink, UploadStats,
    envelope_credentials, fetch_capabilities, recover,
};

pub use backup_tree::{BackupReport, BackupTreeError, EmptyRoot, back_up_directory};
pub use restore_to_disk::{RestoreToDiskError, restore_to_directory};
pub use restore_tree::{
    RestoreFailure, RestoreReport, RestoreTreeError, UnreadableFile, restore_tree,
};
pub use tree_listing::{SkipReason, Skipped};
