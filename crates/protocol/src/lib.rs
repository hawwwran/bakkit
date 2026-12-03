// SPDX-License-Identifier: AGPL-3.0-or-later
//! Versioned HTTP API types shared by the native client and the browser
//! bindings. The API version here is independent of the repository format
//! version in `bakkit-core`: either can change without the other.

mod account;
mod capabilities;
mod hex;
mod lifecycle;
mod signing;
mod storage;

pub use account::{
    AccountInfo, AccountState, ChallengePurpose, ChallengeRequest, ChallengeResponse, ClaimRequest,
    ClaimResponse, ClaimSignatures, Device, DeviceList, DeviceState, EnvelopeResponse, ErrorBody,
    ErrorCode, OperationRequest, OperationResponse, SessionInfo, SessionRequest, SessionResponse,
    SessionToken,
};
pub use capabilities::{Capabilities, Incompatibility, ServerPolicy};
pub use hex::{Hex, HexBytes, InvalidHex};
pub use lifecycle::{
    ClosureStatus, EventsPage, Footprint, Lease, LifecycleEvent, LifecyclePolicy, LifecycleStatus,
    RemovalReason, RetentionSettings, VersionCounts, VersionLifecycle, VersionState,
};
pub use signing::{
    ChallengeBinding, Claim, Commit, Credential, InvalidServerId, KeyId, Message, Operation,
    PUBLIC_KEY_LEN, Role, SIGNATURE_LEN, Scope, ServerId, VersionEntry,
};
pub use storage::{
    CommitRequest, CommitResponse, CommitVersion, CommittedVersion, MAX_OBJECT_BYTES,
    MAX_OBJECTS_PER_PLAN, MAX_REFERENCES_PER_PLAN, MAX_VERSIONS_PER_COMMIT, ObjectRef, PlanAnswer,
    PlanObject, PlanRequest, PlanResponse, PlanState, StoredObjectResponse, Usage, VersionKind,
    VersionRecord, VersionsPage,
};

/// Version of the HTTP API this build speaks (`/api/v1/...`).
pub const API_VERSION: u32 = 1;

/// The only request-signature algorithm of API v1.
pub const SIGNATURE_ALGORITHM: &str = "ed25519";
