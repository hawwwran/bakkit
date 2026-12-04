-- The agent's database as the builds of M5 to M7 left it: the schema of
-- crates/agent/src/agent/local_state.rs at commit 52553cf, user_version 0,
-- and rows in every table as that code writes them. The test
-- a_database_written_before_versions_were_kept_is_read_and_versioned
-- opens it with the current code. Never edit it: a later format gets a
-- file of its own.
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
INSERT INTO meta VALUES ('last_commit_seq', '42'), ('spool_budget', '1073741824'), ('paused', '1');
INSERT INTO roots VALUES (X'07070707070707070707070707070707', '/home/user/Documents', 1767225600, 0, 1);
INSERT INTO files VALUES (X'07070707070707070707070707070707', 'notes.txt', X'06060606060606060606060606060606', 0, 13, 420, 1767225600123456789, X'abababababababababababababababababababababababababababababababab', NULL, 42, 0);
INSERT INTO files VALUES (X'07070707070707070707070707070707', 'latest', X'05050505050505050505050505050505', 1, 0, 511, 1767225600000000000, X'0000000000000000000000000000000000000000000000000000000000000000', X'6e6f7465732e747874', 41, 1);
INSERT INTO dirty VALUES (X'07070707070707070707070707070707', 'a.txt', 100, 130, 100, 2, 5, -3, X'04040404040404040404040404040404');
INSERT INTO spool VALUES (1, X'07070707070707070707070707070707', 'new.txt', X'04040404040404040404040404040404', X'03030303030303030303030303030303', 1767225700);
INSERT INTO spool VALUES (2, X'07070707070707070707070707070707', 'gone.txt', X'02020202020202020202020202020202', NULL, 1767225701);
INSERT INTO spool_objects VALUES (1, 0, 1, X'1111111111111111111111111111111111111111111111111111111111111111', 1024), (1, 1, 2, X'2222222222222222222222222222222222222222222222222222222222222222', 300);
INSERT INTO missed VALUES (X'07070707070707070707070707070707', 'big.iso', 3);
INSERT INTO issues VALUES ('file-changing', '/home/user/Documents/log.txt', 'it changed while it was read', 10, 20, 2);
