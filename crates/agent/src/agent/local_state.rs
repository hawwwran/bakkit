// SPDX-License-Identifier: AGPL-3.0-or-later
//! The agent's database (ADR 0011, section 3): which account and roots it
//! works for, what it last saw committed for every path, what is waiting
//! to be looked at, what the offline spool holds and what it has to tell
//! the user.
//!
//! All SQL of the agent is here. The database is a cache and a queue: what
//! a repository contains is what the server lists.

use std::fmt;
use std::path::Path;

use bakkit_core::{FileId, FileKind, FileManifest, ManifestId, ObjectId, RootId};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

/// The version of the schema, kept in the database's `user_version`
/// (ADR 0014, section 6). The layout of the spool directory is part of it.
const SCHEMA_VERSION: u32 = 1;

/// At index `n`, what brings a database of version `n` to `n + 1`. A
/// migration is never edited once released; a change appends one.
const MIGRATIONS: [&str; SCHEMA_VERSION as usize] = [SCHEMA];

/// Version 1. Every statement may run on a database that has it already:
/// the builds before versions were kept (M5 to M7) wrote this schema and
/// left `user_version` at 0.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS roots (
    root_id BLOB PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    added_at INTEGER NOT NULL,
    rescan INTEGER NOT NULL DEFAULT 1,
    empty_confirmed INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS files (
    root_id BLOB NOT NULL,
    relative_path TEXT NOT NULL,
    file_id BLOB NOT NULL,
    is_link INTEGER NOT NULL,
    size INTEGER NOT NULL,
    mode INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    content_sha256 BLOB NOT NULL,
    link_target BLOB,
    commit_seq INTEGER NOT NULL,
    stale INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (root_id, relative_path)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS dirty (
    root_id BLOB NOT NULL,
    relative_path TEXT NOT NULL,
    first_seen INTEGER NOT NULL,
    due_at INTEGER NOT NULL,
    missing_since INTEGER,
    attempts INTEGER NOT NULL DEFAULT 0,
    uncaptured_size INTEGER,
    uncaptured_mtime_ns INTEGER,
    file_id BLOB,
    PRIMARY KEY (root_id, relative_path)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS dirty_due ON dirty (due_at);
CREATE TABLE IF NOT EXISTS spool (
    spool_seq INTEGER PRIMARY KEY AUTOINCREMENT,
    root_id BLOB NOT NULL,
    relative_path TEXT NOT NULL,
    file_id BLOB NOT NULL,
    manifest_id BLOB,
    captured_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS spool_objects (
    spool_seq INTEGER NOT NULL,
    position INTEGER NOT NULL,
    object_type INTEGER NOT NULL,
    object_id BLOB NOT NULL,
    bytes INTEGER NOT NULL,
    PRIMARY KEY (spool_seq, position)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS spool_objects_by_id ON spool_objects (object_type, object_id);
CREATE TABLE IF NOT EXISTS missed (
    root_id BLOB NOT NULL,
    relative_path TEXT NOT NULL,
    changes INTEGER NOT NULL,
    PRIMARY KEY (root_id, relative_path)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS issues (
    kind TEXT NOT NULL,
    subject TEXT NOT NULL,
    detail TEXT NOT NULL,
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (kind, subject)
) WITHOUT ROWID;
";

#[derive(Debug)]
pub enum StateError {
    Database(rusqlite::Error),
    /// A later version of the program wrote the database. It is left as
    /// it is: what this version does not know it could not keep.
    Newer {
        found: u32,
    },
}

impl From<rusqlite::Error> for StateError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "the agent's database: {error}"),
            Self::Newer { found } => write!(
                f,
                "the agent's database was written by a newer version of Bakkit \
                 (version {found} of its format; this one reads up to {SCHEMA_VERSION}); \
                 install that version again, nothing was changed"
            ),
        }
    }
}

impl std::error::Error for StateError {}

type Outcome<T> = Result<T, StateError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RootRecord {
    pub(crate) root_id: RootId,
    pub(crate) path: String,
    pub(crate) rescan: bool,
    /// The user said that this root's files really are gone.
    pub(crate) empty_confirmed: bool,
}

/// What a path looked like in the version this device last stored for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileRecord {
    pub(crate) file_id: FileId,
    pub(crate) content: RecordedContent,
    pub(crate) mode: u32,
    pub(crate) mtime_ns: i64,
    /// Zero while the version is in the spool and not committed yet.
    pub(crate) commit_seq: u64,
    /// The version is leaving the server or could not be sent: the file
    /// is backed up again whatever it looks like.
    pub(crate) stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordedContent {
    File { size: u64, sha256: [u8; 32] },
    Symlink { target: Vec<u8> },
}

impl FileRecord {
    pub(crate) fn of(manifest: &FileManifest, commit_seq: u64) -> Self {
        Self {
            file_id: manifest.file_id,
            content: match &manifest.kind {
                FileKind::File => RecordedContent::File {
                    size: manifest.size,
                    sha256: manifest.content_sha256,
                },
                FileKind::Symlink { target } => RecordedContent::Symlink {
                    target: target.clone(),
                },
            },
            mode: manifest.mode,
            mtime_ns: manifest.mtime_ns,
            commit_seq,
            stale: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirtyRecord {
    pub(crate) root_id: RootId,
    pub(crate) relative_path: String,
    pub(crate) missing_since: Option<i64>,
    pub(crate) attempts: u32,
    /// Size and time of the state that did not fit the spool, so that the
    /// same state is not counted as missed twice.
    pub(crate) uncaptured: Option<(u64, i64)>,
    /// The ID chosen for a file that has no record yet. Kept from before
    /// its first upload: a commit whose answer got lost is on the server
    /// under this ID, and the next try has to be a version of the same
    /// file, or a later deletion would end only one of the two.
    pub(crate) file_id: Option<FileId>,
}

/// One version captured while the server could not be reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpoolEntry {
    pub(crate) spool_seq: i64,
    pub(crate) root_id: RootId,
    pub(crate) relative_path: String,
    pub(crate) file_id: FileId,
    /// None for a deletion.
    pub(crate) manifest_id: Option<ManifestId>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Issue {
    pub kind: String,
    pub subject: String,
    pub detail: String,
    pub first_seen: i64,
    pub last_seen: i64,
    pub count: u64,
}

pub(crate) struct LocalState {
    db: Connection,
}

impl LocalState {
    pub(crate) fn open(path: &Path) -> Outcome<Self> {
        let mut db = Connection::open(path)?;
        // Before the journal mode, which is kept in the file: a newer state
        // is left as it is.
        Self::refuse_newer(Self::version(&db)?)?;
        // What the queue accepted has to survive a power cut.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Self::migrate(&mut db)?;
        Ok(Self { db })
    }

    fn version(db: &Connection) -> Outcome<u32> {
        Ok(db.pragma_query_value(None, "user_version", |row| row.get(0))?)
    }

    fn refuse_newer(found: u32) -> Outcome<()> {
        if found > SCHEMA_VERSION {
            return Err(StateError::Newer { found });
        }
        Ok(())
    }

    /// Brings the database to `SCHEMA_VERSION` in one transaction.
    fn migrate(db: &mut Connection) -> Outcome<()> {
        if Self::version(db)? == SCHEMA_VERSION {
            return Ok(());
        }
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Again inside the transaction: another program may have opened it.
        let found = Self::version(&transaction)?;
        Self::refuse_newer(found)?;
        for migration in &MIGRATIONS[found as usize..] {
            transaction.execute_batch(migration)?;
        }
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn text(&self, key: &str) -> Outcome<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT value FROM meta WHERE key = ?", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub(crate) fn set_text(&self, key: &str, value: &str) -> Outcome<()> {
        self.db.execute(
            "INSERT INTO meta (key, value) VALUES (?, ?)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub(crate) fn remove(&self, key: &str) -> Outcome<()> {
        self.db.execute("DELETE FROM meta WHERE key = ?", [key])?;
        Ok(())
    }

    pub(crate) fn integer(&self, key: &str) -> Outcome<Option<i64>> {
        Ok(self.text(key)?.and_then(|text| text.parse().ok()))
    }

    pub(crate) fn set_integer(&self, key: &str, value: i64) -> Outcome<()> {
        self.set_text(key, &value.to_string())
    }

    pub(crate) fn roots(&self) -> Outcome<Vec<RootRecord>> {
        let mut statement = self
            .db
            .prepare("SELECT root_id, path, rescan, empty_confirmed FROM roots ORDER BY path")?;
        let rows = statement.query_map([], |row| {
            Ok(RootRecord {
                root_id: RootId::from_bytes(row.get(0)?),
                path: row.get(1)?,
                rescan: row.get(2)?,
                empty_confirmed: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn insert_root(&self, root_id: RootId, path: &str, now: i64) -> Outcome<()> {
        self.db.execute(
            "INSERT INTO roots (root_id, path, added_at) VALUES (?, ?, ?)",
            params![root_id.as_bytes(), path, now],
        )?;
        Ok(())
    }

    /// Forgets a root and what was waiting for it. What the spool captured
    /// stays: those are versions of files the user had selected.
    pub(crate) fn remove_root(&mut self, root_id: RootId) -> Outcome<()> {
        let id = root_id.as_bytes().as_slice();
        let transaction = self.db.transaction()?;
        for table in ["roots", "files", "dirty", "missed"] {
            transaction.execute(&format!("DELETE FROM {table} WHERE root_id = ?"), [id])?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn set_rescan(&self, root_id: RootId, rescan: bool) -> Outcome<()> {
        self.db.execute(
            "UPDATE roots SET rescan = ? WHERE root_id = ?",
            params![rescan, root_id.as_bytes()],
        )?;
        Ok(())
    }

    pub(crate) fn set_rescan_everywhere(&self) -> Outcome<()> {
        self.db.execute("UPDATE roots SET rescan = 1", [])?;
        Ok(())
    }

    pub(crate) fn set_empty_confirmed(&self, root_id: RootId, confirmed: bool) -> Outcome<()> {
        self.db.execute(
            "UPDATE roots SET empty_confirmed = ? WHERE root_id = ?",
            params![confirmed, root_id.as_bytes()],
        )?;
        Ok(())
    }

    pub(crate) fn file(&self, root_id: RootId, path: &str) -> Outcome<Option<FileRecord>> {
        Ok(self
            .db
            .query_row(
                "SELECT file_id, is_link, size, mode, mtime_ns, content_sha256, link_target,
                        commit_seq, stale
                   FROM files WHERE root_id = ? AND relative_path = ?",
                params![root_id.as_bytes(), path],
                |row| file_record(row, 0),
            )
            .optional()?)
    }

    /// Every recorded path of a root with its record.
    pub(crate) fn files_of(&self, root_id: RootId) -> Outcome<Vec<(String, FileRecord)>> {
        let mut statement = self.db.prepare(
            "SELECT relative_path, file_id, is_link, size, mode, mtime_ns, content_sha256,
                    link_target, commit_seq, stale
               FROM files WHERE root_id = ? ORDER BY relative_path",
        )?;
        let rows = statement.query_map([root_id.as_bytes()], |row| {
            Ok((row.get(0)?, file_record(row, 1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn count_files(&self, root_id: RootId) -> Outcome<u64> {
        self.count(
            "SELECT COUNT(*) FROM files WHERE root_id = ?",
            [root_id.as_bytes()],
        )
    }

    pub(crate) fn put_file(&self, root_id: RootId, path: &str, file: &FileRecord) -> Outcome<()> {
        let (is_link, size, sha256, target) = match &file.content {
            RecordedContent::File { size, sha256 } => (false, *size, sha256.as_slice(), None),
            RecordedContent::Symlink { target } => (true, 0, [].as_slice(), Some(target)),
        };
        self.db.execute(
            "INSERT OR REPLACE INTO files (root_id, relative_path, file_id, is_link, size, mode,
                    mtime_ns, content_sha256, link_target, commit_seq, stale)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                root_id.as_bytes(),
                path,
                file.file_id.as_bytes(),
                is_link,
                size as i64,
                file.mode,
                file.mtime_ns,
                sha256,
                target,
                file.commit_seq as i64,
                file.stale,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn delete_file(&self, root_id: RootId, path: &str) -> Outcome<()> {
        self.db.execute(
            "DELETE FROM files WHERE root_id = ? AND relative_path = ?",
            params![root_id.as_bytes(), path],
        )?;
        Ok(())
    }

    /// A version that was in the spool is committed now. The spool is sent
    /// in the order it was captured, so of several versions of one file the
    /// last to come here is the one its record describes.
    pub(crate) fn set_committed(
        &self,
        root_id: RootId,
        path: &str,
        file_id: FileId,
        commit_seq: u64,
    ) -> Outcome<()> {
        self.db.execute(
            "UPDATE files SET commit_seq = ?
              WHERE root_id = ? AND relative_path = ? AND file_id = ?",
            params![
                commit_seq as i64,
                root_id.as_bytes(),
                path,
                file_id.as_bytes()
            ],
        )?;
        Ok(())
    }

    /// Marks the records whose version is not in `kept` (the numbers of the
    /// versions that stay in the normal history) and returns their paths.
    pub(crate) fn mark_stale_unless(
        &mut self,
        kept: &dyn Fn(u64) -> bool,
    ) -> Outcome<Vec<(RootId, String)>> {
        let leaving: Vec<(RootId, String)> = {
            let mut statement = self.db.prepare(
                "SELECT root_id, relative_path, commit_seq FROM files
                  WHERE commit_seq > 0 AND stale = 0",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    RootId::from_bytes(row.get(0)?),
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            rows.filter_map(|row| match row {
                Ok((_, _, seq)) if kept(seq as u64) => None,
                Ok((root, path, _)) => Some(Ok((root, path))),
                Err(error) => Some(Err(error)),
            })
            .collect::<Result<_, _>>()?
        };
        let transaction = self.db.transaction()?;
        for (root_id, path) in &leaving {
            transaction.execute(
                "UPDATE files SET stale = 1 WHERE root_id = ? AND relative_path = ?",
                params![root_id.as_bytes(), path],
            )?;
        }
        transaction.commit()?;
        Ok(leaving)
    }

    /// Puts a path in the queue, to be looked at from `due_at` on. A path
    /// that is waiting already keeps what is known about it; its time moves
    /// with every new change, but not past `latest`, counted from the first.
    pub(crate) fn mark_dirty(
        &self,
        root_id: RootId,
        path: &str,
        now: i64,
        quiet_for: i64,
        latest: i64,
    ) -> Outcome<()> {
        self.db.execute(
            "INSERT INTO dirty (root_id, relative_path, first_seen, due_at) VALUES (?1, ?2, ?3, ?3 + ?4)
             ON CONFLICT (root_id, relative_path) DO UPDATE
                SET due_at = MAX(due_at, MIN(?3 + ?4, first_seen + ?5))",
            params![root_id.as_bytes(), path, now, quiet_for, latest],
        )?;
        Ok(())
    }

    pub(crate) fn due(&self, now: i64, limit: usize) -> Outcome<Vec<DirtyRecord>> {
        let mut statement = self.db.prepare(
            "SELECT root_id, relative_path, missing_since, attempts, uncaptured_size,
                    uncaptured_mtime_ns, file_id
               FROM dirty WHERE due_at <= ? ORDER BY due_at, root_id, relative_path LIMIT ?",
        )?;
        let rows = statement.query_map(params![now, limit as i64], |row| {
            let size: Option<i64> = row.get(4)?;
            let mtime_ns: Option<i64> = row.get(5)?;
            let file_id: Option<[u8; 16]> = row.get(6)?;
            Ok(DirtyRecord {
                root_id: RootId::from_bytes(row.get(0)?),
                relative_path: row.get(1)?,
                missing_since: row.get(2)?,
                attempts: row.get(3)?,
                uncaptured: size.map(|size| size as u64).zip(mtime_ns),
                file_id: file_id.map(FileId::from_bytes),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When the earliest waiting path may be looked at.
    pub(crate) fn next_due(&self) -> Outcome<Option<i64>> {
        Ok(self
            .db
            .query_row("SELECT MIN(due_at) FROM dirty", [], |row| row.get(0))?)
    }

    pub(crate) fn count_dirty(&self) -> Outcome<u64> {
        self.count("SELECT COUNT(*) FROM dirty", [])
    }

    /// Remembers the ID a new file is going to be backed up under.
    pub(crate) fn set_new_file_id(
        &self,
        root_id: RootId,
        path: &str,
        file_id: FileId,
    ) -> Outcome<()> {
        self.db.execute(
            "UPDATE dirty SET file_id = ? WHERE root_id = ? AND relative_path = ?",
            params![file_id.as_bytes(), root_id.as_bytes(), path],
        )?;
        Ok(())
    }

    /// Keeps a path in the queue for later, with what was learned.
    pub(crate) fn put_back(&self, dirty: &DirtyRecord, due_at: i64) -> Outcome<()> {
        let (size, mtime_ns) = dirty.uncaptured.unzip();
        self.db.execute(
            "UPDATE dirty SET due_at = ?, missing_since = ?, attempts = ?, uncaptured_size = ?,
                    uncaptured_mtime_ns = ?
              WHERE root_id = ? AND relative_path = ?",
            params![
                due_at,
                dirty.missing_since,
                dirty.attempts,
                size.map(|size: u64| size as i64),
                mtime_ns,
                dirty.root_id.as_bytes(),
                dirty.relative_path,
            ],
        )?;
        Ok(())
    }

    /// Makes the waiting paths of a root due now.
    pub(crate) fn hurry(&self, root_id: RootId, now: i64) -> Outcome<()> {
        self.db.execute(
            "UPDATE dirty SET due_at = MIN(due_at, ?) WHERE root_id = ?",
            params![now, root_id.as_bytes()],
        )?;
        Ok(())
    }

    pub(crate) fn clear_dirty(&self, root_id: RootId, path: &str) -> Outcome<()> {
        self.db.execute(
            "DELETE FROM dirty WHERE root_id = ? AND relative_path = ?",
            params![root_id.as_bytes(), path],
        )?;
        Ok(())
    }

    /// Runs `work` as one transaction: all of it is recorded or none.
    pub(crate) fn atomically<T>(&mut self, work: impl FnOnce(&Self) -> Outcome<T>) -> Outcome<T> {
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        match work(self) {
            Ok(value) => {
                self.db.execute_batch("COMMIT")?;
                Ok(value)
            }
            Err(error) => {
                let _ = self.db.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    pub(crate) fn add_spool_entry(
        &self,
        entry: &SpoolEntry,
        objects: &[(ObjectId, u64)],
        now: i64,
    ) -> Outcome<i64> {
        self.db.execute(
            "INSERT INTO spool (root_id, relative_path, file_id, manifest_id, captured_at)
             VALUES (?, ?, ?, ?, ?)",
            params![
                entry.root_id.as_bytes(),
                entry.relative_path,
                entry.file_id.as_bytes(),
                entry.manifest_id.as_ref().map(ManifestId::as_bytes),
                now,
            ],
        )?;
        let spool_seq = self.db.last_insert_rowid();
        let mut insert = self.db.prepare(
            "INSERT INTO spool_objects (spool_seq, position, object_type, object_id, bytes)
             VALUES (?, ?, ?, ?, ?)",
        )?;
        for (position, (id, bytes)) in objects.iter().enumerate() {
            insert.execute(params![
                spool_seq,
                position as i64,
                id.object_type() as u8,
                id.as_bytes(),
                *bytes as i64,
            ])?;
        }
        Ok(spool_seq)
    }

    /// The oldest captured versions, in the order they were captured.
    pub(crate) fn spool_entries(&self, limit: usize) -> Outcome<Vec<SpoolEntry>> {
        let mut statement = self.db.prepare(
            "SELECT spool_seq, root_id, relative_path, file_id, manifest_id
               FROM spool ORDER BY spool_seq LIMIT ?",
        )?;
        let rows = statement.query_map([limit as i64], |row| {
            let manifest_id: Option<[u8; 16]> = row.get(4)?;
            Ok(SpoolEntry {
                spool_seq: row.get(0)?,
                root_id: RootId::from_bytes(row.get(1)?),
                relative_path: row.get(2)?,
                file_id: FileId::from_bytes(row.get(3)?),
                manifest_id: manifest_id.map(ManifestId::from_bytes),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Type and ID of an entry's objects, children before parents.
    pub(crate) fn spool_objects(&self, spool_seq: i64) -> Outcome<Vec<(u8, Vec<u8>)>> {
        let mut statement = self.db.prepare(
            "SELECT object_type, object_id FROM spool_objects WHERE spool_seq = ? ORDER BY position",
        )?;
        let rows = statement.query_map([spool_seq], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether an entry other than `except` names the object.
    pub(crate) fn spool_has_object(&self, object: &ObjectId, except: i64) -> Outcome<bool> {
        Ok(self.count(
            "SELECT COUNT(*) FROM spool_objects
              WHERE object_type = ? AND object_id = ? AND spool_seq <> ?",
            params![object.object_type() as u8, object.as_bytes(), except],
        )? > 0)
    }

    /// Removes an entry and returns the objects no other entry names.
    pub(crate) fn remove_spool_entry(&mut self, spool_seq: i64) -> Outcome<Vec<(u8, Vec<u8>)>> {
        let transaction = self.db.transaction()?;
        let orphans = {
            let mut statement = transaction.prepare(
                "SELECT DISTINCT mine.object_type, mine.object_id FROM spool_objects mine
                  WHERE mine.spool_seq = ?1 AND NOT EXISTS (
                        SELECT 1 FROM spool_objects other
                         WHERE other.object_type = mine.object_type
                           AND other.object_id = mine.object_id AND other.spool_seq <> ?1)",
            )?;
            let rows = statement.query_map([spool_seq], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        transaction.execute("DELETE FROM spool_objects WHERE spool_seq = ?", [spool_seq])?;
        transaction.execute("DELETE FROM spool WHERE spool_seq = ?", [spool_seq])?;
        transaction.commit()?;
        Ok(orphans)
    }

    pub(crate) fn count_spool(&self) -> Outcome<u64> {
        self.count("SELECT COUNT(*) FROM spool", [])
    }

    /// Bytes of the objects the spool holds, every object counted once.
    pub(crate) fn spool_bytes(&self) -> Outcome<u64> {
        self.count(
            "SELECT COALESCE(SUM(bytes), 0) FROM (
                 SELECT MAX(bytes) AS bytes FROM spool_objects GROUP BY object_type, object_id)",
            [],
        )
    }

    /// One more change of a path that no capture holds.
    pub(crate) fn add_missed(&self, root_id: RootId, path: &str) -> Outcome<()> {
        self.db.execute(
            "INSERT INTO missed (root_id, relative_path, changes) VALUES (?, ?, 1)
             ON CONFLICT (root_id, relative_path) DO UPDATE SET changes = changes + 1",
            params![root_id.as_bytes(), path],
        )?;
        Ok(())
    }

    /// How many changes of how many files were not captured.
    pub(crate) fn missed(&self) -> Outcome<(u64, u64)> {
        Ok(self.db.query_row(
            "SELECT COALESCE(SUM(changes), 0), COUNT(*) FROM missed",
            [],
            |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64)),
        )?)
    }

    pub(crate) fn clear_missed(&self) -> Outcome<()> {
        self.db.execute("DELETE FROM missed", [])?;
        Ok(())
    }

    /// Notes that something is wrong. Seen again, it is the same issue
    /// with a higher count and the newest detail.
    pub(crate) fn raise(&self, kind: &str, subject: &str, detail: &str, now: i64) -> Outcome<()> {
        self.db.execute(
            "INSERT INTO issues (kind, subject, detail, first_seen, last_seen, count)
             VALUES (?1, ?2, ?3, ?4, ?4, 1)
             ON CONFLICT (kind, subject) DO UPDATE
                SET detail = excluded.detail, last_seen = excluded.last_seen, count = count + 1",
            params![kind, subject, detail, now],
        )?;
        Ok(())
    }

    /// Like [`Self::raise`] for an issue that is a state and not an event:
    /// seeing it again changes its detail and not its count.
    pub(crate) fn state_issue(
        &self,
        kind: &str,
        subject: &str,
        detail: &str,
        now: i64,
    ) -> Outcome<()> {
        self.db.execute(
            "INSERT INTO issues (kind, subject, detail, first_seen, last_seen, count)
             VALUES (?1, ?2, ?3, ?4, ?4, 1)
             ON CONFLICT (kind, subject) DO UPDATE
                SET detail = excluded.detail, last_seen = excluded.last_seen",
            params![kind, subject, detail, now],
        )?;
        Ok(())
    }

    pub(crate) fn settle(&self, kind: &str, subject: &str) -> Outcome<()> {
        self.db.execute(
            "DELETE FROM issues WHERE kind = ? AND subject = ?",
            params![kind, subject],
        )?;
        Ok(())
    }

    /// Ends the issues of a kind about anything below a directory.
    pub(crate) fn settle_below(&self, kind: &str, directory: &str) -> Outcome<()> {
        let prefix = format!("{directory}/");
        self.db.execute(
            "DELETE FROM issues WHERE kind = ?1 AND substr(subject, 1, length(?2)) = ?2",
            params![kind, prefix],
        )?;
        Ok(())
    }

    pub(crate) fn settle_kind(&self, kind: &str) -> Outcome<()> {
        self.db
            .execute("DELETE FROM issues WHERE kind = ?", [kind])?;
        Ok(())
    }

    pub(crate) fn issues(&self) -> Outcome<Vec<Issue>> {
        let mut statement = self.db.prepare(
            "SELECT kind, subject, detail, first_seen, last_seen, count FROM issues
              ORDER BY first_seen, kind, subject",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Issue {
                kind: row.get(0)?,
                subject: row.get(1)?,
                detail: row.get(2)?,
                first_seen: row.get(3)?,
                last_seen: row.get(4)?,
                count: row.get::<_, i64>(5)? as u64,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn count(&self, sql: &str, parameters: impl rusqlite::Params) -> Outcome<u64> {
        Ok(self
            .db
            .query_row(sql, parameters, |row| row.get::<_, i64>(0))? as u64)
    }
}

fn file_record(row: &Row<'_>, first: usize) -> rusqlite::Result<FileRecord> {
    let is_link: bool = row.get(first + 1)?;
    let content = if is_link {
        RecordedContent::Symlink {
            target: row
                .get::<_, Option<Vec<u8>>>(first + 6)?
                .unwrap_or_default(),
        }
    } else {
        RecordedContent::File {
            size: row.get::<_, i64>(first + 2)? as u64,
            sha256: row.get(first + 5)?,
        }
    };
    Ok(FileRecord {
        file_id: FileId::from_bytes(row.get(first)?),
        content,
        mode: row.get(first + 3)?,
        mtime_ns: row.get(first + 4)?,
        commit_seq: row.get::<_, i64>(first + 7)? as u64,
        stale: row.get(first + 8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::testing::Scratch;

    const ROOT: RootId = RootId::from_bytes([7; 16]);

    fn state(scratch: &Scratch) -> LocalState {
        LocalState::open(&scratch.path().join("agent.db")).unwrap()
    }

    fn user_version(path: &Path) -> u32 {
        Connection::open(path)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_new_database_has_the_current_version() {
        let scratch = Scratch::new("version-new");
        drop(state(&scratch));
        assert_eq!(
            user_version(&scratch.path().join("agent.db")),
            SCHEMA_VERSION
        );
    }

    #[test]
    fn a_database_written_before_versions_were_kept_is_read_and_versioned() {
        let scratch = Scratch::new("version-m7");
        let path = scratch.path().join("agent.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(include_str!("../../../../fixtures/agent-state/m7.sql"))
            .unwrap();
        assert_eq!(user_version(&path), 0);

        let state = LocalState::open(&path).unwrap();
        assert_eq!(user_version(&path), SCHEMA_VERSION);
        assert_eq!(state.integer("last_commit_seq").unwrap(), Some(42));
        assert_eq!(state.integer("paused").unwrap(), Some(1));
        assert_eq!(
            state.roots().unwrap(),
            [RootRecord {
                root_id: ROOT,
                path: "/home/user/Documents".into(),
                rescan: false,
                empty_confirmed: true,
            }]
        );
        assert_eq!(
            state.file(ROOT, "notes.txt").unwrap(),
            Some(FileRecord {
                file_id: FileId::from_bytes([6; 16]),
                content: RecordedContent::File {
                    size: 13,
                    sha256: [0xab; 32],
                },
                mode: 0o644,
                mtime_ns: 1_767_225_600_123_456_789,
                commit_seq: 42,
                stale: false,
            })
        );
        let link = state.file(ROOT, "latest").unwrap().unwrap();
        assert_eq!(
            (link.content, link.stale),
            (
                RecordedContent::Symlink {
                    target: b"notes.txt".to_vec()
                },
                true
            )
        );
        assert_eq!(
            state.due(130, 10).unwrap(),
            [DirtyRecord {
                root_id: ROOT,
                relative_path: "a.txt".into(),
                missing_since: Some(100),
                attempts: 2,
                uncaptured: Some((5, -3)),
                file_id: Some(FileId::from_bytes([4; 16])),
            }]
        );
        let spool = state.spool_entries(10).unwrap();
        assert_eq!(
            spool
                .iter()
                .map(|entry| (
                    entry.spool_seq,
                    entry.relative_path.as_str(),
                    entry.manifest_id
                ))
                .collect::<Vec<_>>(),
            [
                (1, "new.txt", Some(ManifestId::from_bytes([3; 16]))),
                (2, "gone.txt", None)
            ]
        );
        assert_eq!(
            state.spool_objects(1).unwrap(),
            [(1, vec![0x11; 32]), (2, vec![0x22; 32])]
        );
        assert_eq!(state.missed().unwrap(), (3, 1));
        let issues = state.issues().unwrap();
        assert_eq!(
            issues
                .iter()
                .map(|issue| (issue.kind.as_str(), issue.count))
                .collect::<Vec<_>>(),
            [("file-changing", 2)]
        );
        drop(state);
        // And again, now that it has a version.
        assert_eq!(LocalState::open(&path).unwrap().roots().unwrap().len(), 1);
    }

    #[test]
    fn a_database_of_a_later_version_is_refused_and_left_as_it_is() {
        let scratch = Scratch::new("version-later");
        let path = scratch.path().join("agent.db");
        drop(state(&scratch));
        let later = Connection::open(&path).unwrap();
        later
            .execute_batch("CREATE TABLE later (x INTEGER); INSERT INTO later VALUES (1);")
            .unwrap();
        later
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        later.pragma_update(None, "journal_mode", "DELETE").unwrap();
        drop(later);

        match LocalState::open(&path).err() {
            Some(StateError::Newer { found }) => assert_eq!(found, SCHEMA_VERSION + 1),
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert_eq!(user_version(&path), SCHEMA_VERSION + 1);
        let after = Connection::open(&path).unwrap();
        let rows: i64 = after
            .query_row("SELECT COUNT(*) FROM later", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        let journal: String = after
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "delete");
    }

    #[test]
    fn a_path_is_due_when_it_was_quiet_and_at_the_latest_a_minute_after_its_first_change() {
        let scratch = Scratch::new("due");
        let state = state(&scratch);
        state.mark_dirty(ROOT, "log.txt", 100, 2, 60).unwrap();
        assert_eq!(state.next_due().unwrap(), Some(102));
        // Every new change moves the time.
        state.mark_dirty(ROOT, "log.txt", 101, 2, 60).unwrap();
        assert_eq!(state.next_due().unwrap(), Some(103));
        assert_eq!(state.due(102, 10).unwrap(), []);
        // But not for ever: a file that is written all the time is still
        // looked at.
        for now in 102..400 {
            state.mark_dirty(ROOT, "log.txt", now, 2, 60).unwrap();
        }
        assert_eq!(state.next_due().unwrap(), Some(160));
        assert_eq!(state.count_dirty().unwrap(), 1);
    }

    #[test]
    fn what_was_learned_about_a_waiting_path_survives_new_changes_and_a_restart() {
        let scratch = Scratch::new("queue");
        let state = state(&scratch);
        state.mark_dirty(ROOT, "a.txt", 100, 0, 0).unwrap();
        let mut dirty = state.due(100, 10).unwrap().remove(0);
        dirty.missing_since = Some(100);
        dirty.attempts = 2;
        dirty.uncaptured = Some((5, -3));
        dirty.file_id = Some(FileId::from_bytes([6; 16]));
        state
            .set_new_file_id(ROOT, "a.txt", FileId::from_bytes([6; 16]))
            .unwrap();
        state.put_back(&dirty, 130).unwrap();
        state.mark_dirty(ROOT, "a.txt", 110, 2, 60).unwrap();
        drop(state);

        let state = LocalState::open(&scratch.path().join("agent.db")).unwrap();
        assert_eq!(state.due(129, 10).unwrap(), []);
        assert_eq!(state.due(130, 10).unwrap(), [dirty]);
    }

    #[test]
    fn an_issue_seen_again_is_one_issue_with_a_count() {
        let scratch = Scratch::new("issues");
        let state = state(&scratch);
        state.raise("file-changing", "/a", "first", 10).unwrap();
        state.raise("file-changing", "/a", "second", 20).unwrap();
        state.raise("file-changing", "/b", "other", 30).unwrap();
        state.state_issue("quota", "", "full", 40).unwrap();
        state.state_issue("quota", "", "still full", 50).unwrap();
        let issues = state.issues().unwrap();
        assert_eq!(issues.len(), 3);
        assert_eq!(
            (
                issues[0].detail.as_str(),
                issues[0].first_seen,
                issues[0].last_seen,
                issues[0].count
            ),
            ("second", 10, 20, 2)
        );
        assert_eq!(
            (issues[2].detail.as_str(), issues[2].count),
            ("still full", 1)
        );
        state.settle("file-changing", "/a").unwrap();
        state.settle_kind("quota").unwrap();
        assert_eq!(state.issues().unwrap().len(), 1);

        // What is said about the files of a folder ends with the folder,
        // and a folder whose name only begins the same keeps its own.
        state.raise("file-changing", "/docs/x%y", "x", 60).unwrap();
        state.raise("file-changing", "/docs2/z", "z", 70).unwrap();
        state.settle_below("file-changing", "/docs").unwrap();
        let left: Vec<String> = state
            .issues()
            .unwrap()
            .into_iter()
            .map(|issue| issue.subject)
            .collect();
        assert_eq!(left, ["/b", "/docs2/z"]);
    }

    /// A file captured twice while offline: its record describes the
    /// second capture and gets the second commit's number, whichever way
    /// the numbers come.
    #[test]
    fn of_two_replayed_versions_the_record_has_the_number_of_the_last() {
        let scratch = Scratch::new("replayed");
        let state = state(&scratch);
        let file_id = FileId::from_bytes([4; 16]);
        let record = FileRecord {
            file_id,
            content: RecordedContent::File {
                size: 2,
                sha256: [9; 32],
            },
            mode: 0o644,
            mtime_ns: 5,
            commit_seq: 0,
            stale: false,
        };
        state.put_file(ROOT, "f.txt", &record).unwrap();
        state.set_committed(ROOT, "f.txt", file_id, 10).unwrap();
        state.set_committed(ROOT, "f.txt", file_id, 11).unwrap();
        // The version of a file that was at this path before is not it.
        state
            .set_committed(ROOT, "f.txt", FileId::from_bytes([5; 16]), 12)
            .unwrap();
        assert_eq!(state.file(ROOT, "f.txt").unwrap().unwrap().commit_seq, 11);
    }
}
