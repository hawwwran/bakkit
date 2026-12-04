// SPDX-License-Identifier: AGPL-3.0-or-later
//! Recovery in the browser (ADR 0013): what the page's worker calls.
//!
//! One [`Recovery`] is one unlocked account. It holds the read key and the
//! two data keys and nothing that could change the account: an action that
//! changes something takes the recovery words again, derives the
//! management key for that one request and drops it.
//!
//! Every call here blocks until the server has answered, which a worker
//! may do. Data goes to the page as JSON text; file content as bytes.

use std::collections::BTreeSet;

use bakkit_client::{
    AccountClient, Catalog, Change, Connection, ExportPlan, ExportReport, Exporter, FetchError,
    IndexHeader, Kept, LoopbackHttp, ReadLease, Selection, ServerUrl, Session, Step,
    envelope_credentials, fetch_capabilities, recover, root_folder, state_label,
};
use bakkit_core::{
    AccountId, ContentReader, FileKind, REPOSITORY_FORMAT_VERSION, RecoverySecret, Repository,
    RepositoryId,
};
use bakkit_protocol::{Credential, Hex, Scope};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

fn failed(reason: impl std::fmt::Display) -> JsError {
    JsError::new(&reason.to_string())
}

/// The server at `url`, checked to be a Bakkit server this build can talk
/// to. Plain HTTP is taken for this computer's own addresses only.
fn server(url: &str) -> Result<AccountClient, JsError> {
    let server = ServerUrl::parse(url, LoopbackHttp::Allow).map_err(failed)?;
    let capabilities = fetch_capabilities(&server).map_err(failed)?;
    capabilities
        .check_compatible(REPOSITORY_FORMAT_VERSION)
        .map_err(failed)?;
    let server_id = capabilities
        .server_id
        .parse()
        .map_err(|_| JsError::new("the server's identity is not in the form this version knows"))?;
    Ok(AccountClient::new(server, server_id))
}

/// An archive being made, with the lease that keeps the server from
/// removing what it reads.
struct Running {
    exporter: Exporter,
    lease: Option<ReadLease>,
}

/// One file being read, for a download of that file alone.
struct Reading {
    reader: ContentReader,
    manifest_id: bakkit_core::ManifestId,
    reference_digest: bakkit_core::ReferenceDigest,
    lease: Option<ReadLease>,
}

#[wasm_bindgen]
pub struct Recovery {
    accounts: AccountClient,
    alias: String,
    account_id: AccountId,
    repository_id: RepositoryId,
    repository: Repository,
    read: Credential,
    session: Option<Session>,
    catalog: Option<Catalog>,
    running: Option<Running>,
    reading: Option<Reading>,
}

/// A piece of an archive or of a file, and where the whole stands.
#[wasm_bindgen]
pub struct Piece {
    bytes: Vec<u8>,
    done: bool,
    status: String,
}

#[wasm_bindgen]
impl Piece {
    /// The bytes to write next. Taken once.
    pub fn take(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.bytes)
    }

    #[wasm_bindgen(getter)]
    pub fn done(&self) -> bool {
        self.done
    }

    /// JSON: progress, and at the end the report.
    #[wasm_bindgen(getter)]
    pub fn status(&self) -> String {
        self.status.clone()
    }
}

fn report_json(report: &ExportReport) -> Value {
    json!({
        "files": report.files,
        "bytes": report.bytes,
        "failures": report.failures.iter().map(|(path, reason)| json!({ "path": path, "reason": reason })).collect::<Vec<_>>(),
        "mismatched": report.mismatched,
        "stopped": report.stopped,
        "unprotected": report.unprotected,
        "left_out": report.left_out,
        "complete": report.complete(),
    })
}

fn selection_of(text: &str) -> Result<Selection, JsError> {
    let value: Value = serde_json::from_str(text).map_err(failed)?;
    match value["kind"].as_str() {
        Some("current") => Ok(Selection::Current),
        Some("history") => Ok(Selection::History),
        Some("versions") => value["versions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|id| id.as_str().and_then(|id| id.parse::<Hex<16>>().ok()))
            .collect::<Option<Vec<_>>>()
            .map(Selection::Versions)
            .ok_or_else(|| JsError::new("a version in the selection has no valid ID")),
        _ => Err(JsError::new("the selection is of no known kind")),
    }
}

#[wasm_bindgen]
impl Recovery {
    /// Opens the account behind `alias` on the server at `server_url` with
    /// the recovery words alone: the public envelope is fetched and opened
    /// here, and a read session is asked for with the key inside.
    pub fn unlock(server_url: &str, alias: &str, words: &str) -> Result<Recovery, JsError> {
        let recovery = RecoverySecret::parse(words).map_err(failed)?;
        let accounts = server(server_url)?;
        let recovered = recover(&accounts, alias, &recovery).map_err(failed)?;
        let (_, read) = envelope_credentials(&recovered.secrets);
        let repository = Repository::new(
            recovered.account_id,
            recovered.repository_id,
            &recovered.secrets,
        );
        let session = accounts
            .open_session(recovered.account_id, &read, Scope::Read)
            .map_err(failed)?;
        Ok(Self {
            accounts,
            alias: alias.to_owned(),
            account_id: recovered.account_id,
            repository_id: recovered.repository_id,
            repository,
            read,
            session: Some(session),
            catalog: None,
            running: None,
            reading: None,
        })
    }

    /// Runs `work` on the read session, which is opened again when the
    /// server no longer takes the one at hand.
    fn with_connection<T>(
        &mut self,
        work: impl FnOnce(&mut Connection<'_>, &mut Rest<'_>) -> Result<T, JsError>,
    ) -> Result<T, JsError> {
        let mut connection = match self.session.take() {
            Some(session) => Connection::resume(&self.accounts, &self.read, session),
            None => Connection::open(&self.accounts, self.account_id, &self.read, Scope::Read)
                .map_err(failed)?,
        };
        let mut rest = Rest {
            repository: &self.repository,
            catalog: &mut self.catalog,
            running: &mut self.running,
            reading: &mut self.reading,
        };
        let outcome = work(&mut connection, &mut rest);
        self.session = Some(connection.into_session());
        outcome
    }

    /// JSON: who was unlocked.
    pub fn account(&self) -> String {
        json!({
            "alias": self.alias,
            "account_id": self.account_id.to_string(),
            "repository_id": self.repository_id.to_string(),
        })
        .to_string()
    }

    /// Reads every version's record from the server and returns them as
    /// JSON, oldest first. Kept for the exports that follow.
    pub fn load_catalog(&mut self) -> Result<String, JsError> {
        self.with_connection(|connection, rest| {
            let catalog = Catalog::load(connection, rest.repository).map_err(failed)?;
            // What each file is now, also where that cannot be read: the
            // page has to say that such a file is missing from its list.
            let current: BTreeSet<[u8; 16]> = catalog
                .files_at(None)
                .iter()
                .map(|file| file.version.version_id.0)
                .chain(
                    catalog
                        .unreadable_at(None)
                        .iter()
                        .map(|version| version.version_id.0),
                )
                .collect();
            let versions: Vec<Value> = catalog
                .versions()
                .iter()
                .map(|version| {
                    let (kind, detail) = match &version.change {
                        Change::Content { manifest, .. } => (
                            "content",
                            json!({
                                "path": manifest.relative_path,
                                "size": manifest.size,
                                "modified_ns": manifest.mtime_ns.to_string(),
                                "link": match &manifest.kind {
                                    FileKind::File => Value::Null,
                                    FileKind::Symlink { target } => {
                                        Value::String(String::from_utf8_lossy(target).into_owned())
                                    }
                                },
                            }),
                        ),
                        Change::Deleted => ("deleted", Value::Null),
                        Change::Unreadable => ("unreadable", Value::Null),
                    };
                    json!({
                        "version_id": version.version_id.to_string(),
                        "commit_seq": version.commit_seq,
                        "received_at": version.received_at,
                        "root_id": version.root_id.to_string(),
                        "root": root_folder(&version.root_id.to_string()),
                        "file_id": version.file_id.to_string(),
                        "kind": kind,
                        "content": detail,
                        "state": state_label(version.state),
                        "reason": version.reason.map(|reason| reason.to_string()),
                        "removal_not_before": version.eligible_at,
                        "current": current.contains(&version.version_id.0),
                    })
                })
                .collect();
            *rest.catalog = Some(catalog);
            Ok(json!({ "versions": versions }).to_string())
        })
    }

    /// JSON: the account's state, the server's policy, what is stored and
    /// what happened to it.
    pub fn lifecycle(&mut self) -> Result<String, JsError> {
        self.with_connection(|connection, _| {
            let status = connection.lifecycle().map_err(failed)?;
            let events = connection.events_after(0).map_err(failed)?;
            Ok(json!({
                "account_state": status.account_state.to_string(),
                "server_time": status.server_time,
                "deletion_protection_days": status.policy.deletion_protection_days,
                "retention": {
                    "enabled": status.policy.retention.enabled,
                    "versions_per_window": status.policy.retention.versions_per_window,
                    "window_seconds": status.policy.retention.window_seconds,
                    "horizon_days": status.policy.retention.horizon_days,
                },
                "closure": status.closure.map(|closure| json!({
                    "scheduled_at": closure.scheduled_at,
                    "removal_not_before": closure.eligible_at,
                })),
                "versions": {
                    "kept": status.versions.retained,
                    "pending": status.versions.pending,
                    "held": status.versions.held,
                    "being_removed": status.versions.purging,
                    "next_removal_not_before": status.versions.next_eligible_at,
                },
                "stored_bytes": status.bytes.stored_bytes,
                "quota_bytes": status.bytes.quota_bytes,
                "removal_suspended": status.removal_suspended,
                "events": events.iter().map(|event| json!({
                    "kind": event.kind,
                    "reason": event.reason.map(|reason| reason.to_string()),
                    "version_id": event.version_id.map(|id| id.to_string()),
                    "version_count": event.version_count,
                    "removal_not_before": event.eligible_at,
                    "at": event.created_at,
                })).collect::<Vec<_>>(),
            })
            .to_string())
        })
    }

    /// JSON: what a selection comes to, cut into archives of at most
    /// `archive_bytes` of content. Needs [`Self::load_catalog`] first.
    pub fn plan_export(&self, selection: &str, archive_bytes: f64) -> Result<String, JsError> {
        let plan = self.plan(selection)?;
        let archives: Vec<Value> = plan
            .batches(archive_bytes as u64)
            .into_iter()
            .map(|range| {
                let items = &plan.items[range];
                json!({
                    "files": items.len(),
                    "bytes": items.iter().map(|item| item.bytes()).sum::<u64>(),
                    "first": items.first().map(|item| item.archive_path.clone()),
                    "last": items.last().map(|item| item.archive_path.clone()),
                })
            })
            .collect();
        Ok(json!({
            "files": plan.items.len(),
            "bytes": plan.bytes(),
            "left_out": plan.left_out.len(),
            "archives": archives,
        })
        .to_string())
    }

    /// JSON: every item of the export and the archive that holds it.
    pub fn plan_index(
        &self,
        selection: &str,
        archive_bytes: f64,
        created_at: f64,
    ) -> Result<String, JsError> {
        let plan = self.plan(selection)?;
        let header = IndexHeader::new(
            self.account_id.to_string(),
            self.repository_id.to_string(),
            &selection_of(selection)?,
            created_at as i64,
            0,
            0,
        );
        Ok(plan.index(&header, archive_bytes as u64).to_string())
    }

    fn plan(&self, selection: &str) -> Result<ExportPlan, JsError> {
        let catalog = self
            .catalog
            .as_ref()
            .ok_or_else(|| JsError::new("the list of backups has not been read yet"))?;
        Ok(ExportPlan::of(catalog, &selection_of(selection)?))
    }

    /// Begins archive number `archive` (from 1) of a selection cut as in
    /// [`Self::plan_export`]. `created_at` is the page's clock in Unix
    /// seconds, for the index. One archive is made at a time.
    pub fn begin_export(
        &mut self,
        selection: &str,
        archive_bytes: f64,
        archive: u32,
        created_at: f64,
    ) -> Result<(), JsError> {
        if self.running.is_some() {
            return Err(JsError::new("an export is running already"));
        }
        let chosen = selection_of(selection)?;
        let plan = self.plan(selection)?;
        let batches = plan.batches(archive_bytes as u64);
        let range = batches
            .get((archive as usize).wrapping_sub(1))
            .cloned()
            .ok_or_else(|| JsError::new("the export has no archive of that number"))?;
        let header = IndexHeader::new(
            self.account_id.to_string(),
            self.repository_id.to_string(),
            &chosen,
            created_at as i64,
            archive as usize,
            batches.len(),
        );
        // What is left out of the export is said in each of its archives:
        // none of them is all of what was asked for.
        let mut exporter = Exporter::new(header, plan.items[range].to_vec(), plan.left_out);
        self.with_connection(|connection, rest| {
            // Before the first object is read. A server that gives no
            // lease still serves the files; the export says that it ran
            // without one.
            let lease = ReadLease::open(connection).ok();
            if lease.is_none() {
                exporter.note_unprotected();
            }
            *rest.running = Some(Running { exporter, lease });
            Ok(())
        })
    }

    /// The next piece of the archive begun with [`Self::begin_export`].
    pub fn export_step(&mut self) -> Result<Piece, JsError> {
        self.with_connection(|connection, rest| {
            let running = rest
                .running
                .as_mut()
                .ok_or_else(|| JsError::new("no export is running"))?;
            if let Some(lease) = running.lease.as_mut() {
                match lease.keep(connection) {
                    Ok(Kept::Unbroken) => {}
                    Ok(Kept::Replaced) => running.exporter.note_unprotected(),
                    Err(_) => {
                        running.lease = None;
                        running.exporter.note_unprotected();
                    }
                }
            }
            let (bytes, done) = match running.exporter.step(rest.repository, connection) {
                Step::More(bytes) => (bytes, false),
                Step::Done(bytes) => (bytes, true),
            };
            let piece = piece_of(&running.exporter, bytes, done);
            if done {
                end(rest.running.take(), connection);
            }
            Ok(piece)
        })
    }

    /// Ends the running archive where it is and gives the lease back. The
    /// piece is the archive's end: with it written, what was made is an
    /// archive that reads and that says it is not complete.
    pub fn stop_export(&mut self, reason: &str) -> Result<Piece, JsError> {
        self.with_connection(|connection, rest| {
            let mut running = rest
                .running
                .take()
                .ok_or_else(|| JsError::new("no export is running"))?;
            let bytes = running.exporter.stop_now(reason);
            let piece = piece_of(&running.exporter, bytes, true);
            end(Some(running), connection);
            Ok(piece)
        })
    }

    /// Begins reading one version, for a download of that file as it is.
    /// JSON: its name and size.
    pub fn begin_file(&mut self, version_id: &str) -> Result<String, JsError> {
        if self.reading.is_some() {
            return Err(JsError::new("a file is being read already"));
        }
        let version_id: Hex<16> = version_id
            .parse()
            .map_err(|_| JsError::new("this is not a version's ID"))?;
        let catalog = self
            .catalog
            .as_ref()
            .ok_or_else(|| JsError::new("the list of backups has not been read yet"))?;
        let version = catalog
            .versions()
            .iter()
            .find(|version| version.version_id == version_id)
            .ok_or_else(|| JsError::new("the server has no such version any more"))?;
        let Change::Content {
            manifest_id,
            manifest,
            reference_digest,
        } = &version.change
        else {
            return Err(JsError::new("this version has no content to download"));
        };
        if matches!(manifest.kind, FileKind::Symlink { .. }) {
            return Err(JsError::new(
                "this is a symbolic link; there is no content to download",
            ));
        }
        let name = manifest
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let described = json!({ "name": name, "size": manifest.size }).to_string();
        let mut reading = Reading {
            reader: ContentReader::new(manifest),
            manifest_id: *manifest_id,
            reference_digest: *reference_digest,
            lease: None,
        };
        self.with_connection(|connection, rest| {
            reading.lease = ReadLease::open(connection).ok();
            *rest.reading = Some(reading);
            Ok(described)
        })
    }

    /// The next chunk of the file begun with [`Self::begin_file`]. An
    /// error ends the reading: what was written before it is not the file.
    pub fn file_step(&mut self) -> Result<Piece, JsError> {
        self.with_connection(|connection, rest| {
            let reading = rest
                .reading
                .as_mut()
                .ok_or_else(|| JsError::new("no file is being read"))?;
            if let Some(lease) = reading.lease.as_mut()
                && lease.keep(connection).is_err()
            {
                reading.lease = None;
            }
            match reading.reader.next_chunk(rest.repository, connection) {
                Ok(Some(bytes)) => Ok(Piece {
                    status: json!({ "bytes": reading.reader.bytes() }).to_string(),
                    bytes,
                    done: false,
                }),
                Ok(None) => {
                    let reading = rest.reading.take().expect("checked above");
                    if let Some(lease) = reading.lease {
                        lease.release(connection);
                    }
                    let bytes = reading.reader.bytes();
                    let matches = reading.reader.into_references().is_some_and(|references| {
                        references.digest(reading.manifest_id) == reading.reference_digest
                    });
                    Ok(Piece {
                        bytes: Vec::new(),
                        done: true,
                        status: json!({ "bytes": bytes, "record_matches": matches }).to_string(),
                    })
                }
                Err(error) => {
                    if let Some(lease) = rest.reading.take().and_then(|reading| reading.lease) {
                        lease.release(connection);
                    }
                    Err(failed(error))
                }
            }
        })
    }

    /// Gives up the file being read and its lease.
    pub fn stop_file(&mut self) -> Result<(), JsError> {
        self.with_connection(|connection, rest| {
            if let Some(lease) = rest.reading.take().and_then(|reading| reading.lease) {
                lease.release(connection);
            }
            Ok(())
        })
    }
}

/// The parts of a [`Recovery`] that work on a connection may use while the
/// connection borrows the rest.
struct Rest<'a> {
    repository: &'a Repository,
    catalog: &'a mut Option<Catalog>,
    running: &'a mut Option<Running>,
    reading: &'a mut Option<Reading>,
}

fn piece_of(exporter: &Exporter, bytes: Vec<u8>, done: bool) -> Piece {
    let (items, of) = exporter.progress();
    let mut status = json!({
        "items": items,
        "of": of,
        "written": exporter.written(),
        "report": report_json(exporter.report()),
    });
    if done {
        status["index"] = exporter.index();
    }
    Piece {
        bytes,
        done,
        status: status.to_string(),
    }
}

fn end(running: Option<Running>, connection: &mut Connection<'_>) {
    if let Some(lease) = running.and_then(|running| running.lease) {
        lease.release(connection);
    }
}

/// One action that only the owner of the recovery words may ask for.
/// `action` is JSON: `{"kind": "recall" | "release" | "schedule-closure" |
/// "cancel-closure", "version_id"?, "deletion_protection_days"?}`.
///
/// The words are used for this one request: the envelope is fetched and
/// opened again, the management key signs the request and is dropped. No
/// [`Recovery`] is needed and none is changed.
#[wasm_bindgen]
pub fn manage(server_url: &str, alias: &str, words: &str, action: &str) -> Result<String, JsError> {
    let action: Value = serde_json::from_str(action).map_err(failed)?;
    let recovery = RecoverySecret::parse(words).map_err(failed)?;
    let accounts = server(server_url)?;
    let recovered = recover(&accounts, alias, &recovery).map_err(failed)?;
    let (management, _) = envelope_credentials(&recovered.secrets);
    let id = recovered.account_id;
    let version = || {
        action["version_id"]
            .as_str()
            .and_then(|id| id.parse::<Hex<16>>().ok())
            .ok_or_else(|| JsError::new("this is not a version's ID"))
    };
    let lifecycle = |outcome: Result<bakkit_protocol::VersionLifecycle, FetchError>| {
        outcome
            .map(|version| {
                json!({ "state": state_label(version.state), "removal_not_before": version.eligible_at })
            })
            .map_err(failed)
    };
    let done = match action["kind"].as_str() {
        Some("recall") => lifecycle(accounts.recall_version(id, &management, version()?))?,
        Some("release") => lifecycle(accounts.release_hold(id, &management, version()?))?,
        Some("schedule-closure") => {
            let days = action["deletion_protection_days"]
                .as_u64()
                .and_then(|days| u32::try_from(days).ok())
                .ok_or_else(|| JsError::new("the protection period shown is missing"))?;
            accounts
                .schedule_closure(id, &management, days)
                .map(|_| json!({}))
                .map_err(failed)?
        }
        Some("cancel-closure") => accounts
            .cancel_closure(id, &management)
            .map(|_| json!({}))
            .map_err(failed)?,
        _ => return Err(JsError::new("the action is of no known kind")),
    };
    Ok(done.to_string())
}
