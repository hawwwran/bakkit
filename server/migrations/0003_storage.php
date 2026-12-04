<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Objects, their reference graph, uploads, versions and accounting (ADR 0009),
// with the lifecycle columns of ADR 0010. Types: see Bakkit\Server\Database.
return [
    // `subject` is an account ID, or sixteen zero bytes for the whole server.
    'CREATE TABLE IF NOT EXISTS storage_usage (
        subject TEXT NOT NULL PRIMARY KEY,
        stored_bytes INTEGER NOT NULL CHECK (stored_bytes >= 0),
        reserved_bytes INTEGER NOT NULL CHECK (reserved_bytes >= 0)
    ) STRICT',
    // The zero bytes as TEXT, as PHP binds them.
    'INSERT OR IGNORE INTO storage_usage (subject, stored_bytes, reserved_bytes) VALUES (CAST(zeroblob(16) AS TEXT), 0, 0)',

    // One row per published object. `size` and `sha256` describe the
    // ciphertext file; `reference_digest` is D(object) of ADR 0009, section 2.
    // `committed`: a version has referred to the object, directly or through
    // other objects. Such an object is removed only after a collection has
    // marked it `release_candidate`; losing its references some other way
    // does not make it garbage.
    "CREATE TABLE IF NOT EXISTS objects (
        repository_id TEXT NOT NULL,
        object_type INTEGER NOT NULL CHECK (object_type BETWEEN 0 AND 255),
        object_id TEXT NOT NULL,
        size INTEGER NOT NULL CHECK (size BETWEEN 0 AND 4294967295),
        sha256 TEXT NOT NULL,
        reference_digest TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('stored', 'purging', 'missing')),
        stored_at TEXT NOT NULL,
        committed INTEGER NOT NULL DEFAULT 0 CHECK (committed IN (0, 1)),
        release_candidate INTEGER NOT NULL DEFAULT 0 CHECK (release_candidate IN (0, 1)),
        PRIMARY KEY (repository_id, object_type, object_id)
    ) STRICT",
    'CREATE INDEX IF NOT EXISTS objects_state ON objects (state, stored_at)',
    'CREATE INDEX IF NOT EXISTS objects_release ON objects (release_candidate, repository_id)',

    // Edges of the graph, one per distinct pair. Rows exist only while the
    // parent is published.
    'CREATE TABLE IF NOT EXISTS object_references (
        repository_id TEXT NOT NULL,
        parent_type INTEGER NOT NULL CHECK (parent_type BETWEEN 0 AND 255),
        parent_id TEXT NOT NULL,
        child_type INTEGER NOT NULL CHECK (child_type BETWEEN 0 AND 255),
        child_id TEXT NOT NULL,
        PRIMARY KEY (repository_id, parent_type, parent_id, child_type, child_id)
    ) STRICT',
    'CREATE INDEX IF NOT EXISTS object_references_child ON object_references (repository_id, child_type, child_id)',

    // `expires_at` is Unix seconds. `commit_request` is the SHA-256 of the
    // accepted commit's signed bytes, for idempotent retries.
    "CREATE TABLE IF NOT EXISTS uploads (
        upload_id TEXT NOT NULL PRIMARY KEY,
        account_id TEXT NOT NULL,
        repository_id TEXT NOT NULL,
        key_id TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('open', 'committed', 'aborted')),
        reserved_bytes INTEGER NOT NULL CHECK (reserved_bytes >= 0),
        object_count INTEGER NOT NULL CHECK (object_count BETWEEN 0 AND 4294967295),
        commit_request TEXT NULL,
        signature TEXT NULL,
        first_commit_seq INTEGER NULL CHECK (first_commit_seq >= 0),
        version_count INTEGER NULL CHECK (version_count BETWEEN 0 AND 4294967295),
        created_at TEXT NOT NULL,
        expires_at INTEGER NOT NULL,
        closed_at TEXT NULL
    ) STRICT",
    'CREATE INDEX IF NOT EXISTS uploads_state ON uploads (state, expires_at)',

    // What an open upload planned; removed when the upload closes. A row
    // keeps its object from being collected as an orphan. `children` is the
    // declared references, each as one type byte and the ID.
    "CREATE TABLE IF NOT EXISTS upload_objects (
        upload_id TEXT NOT NULL,
        object_type INTEGER NOT NULL CHECK (object_type BETWEEN 0 AND 255),
        object_id TEXT NOT NULL,
        repository_id TEXT NOT NULL,
        size INTEGER NOT NULL CHECK (size BETWEEN 0 AND 4294967295),
        sha256 TEXT NOT NULL,
        reference_digest TEXT NOT NULL,
        children TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('planned', 'stored')),
        PRIMARY KEY (upload_id, object_type, object_id)
    ) STRICT",
    'CREATE INDEX IF NOT EXISTS upload_objects_object ON upload_objects (repository_id, object_type, object_id)',

    // `kind` 1 is content (version_id is the manifest's ID), 2 a tombstone.
    // `commit_seq` counts per repository and orders every later decision.
    // `requested_at` and `eligible_at` are Unix seconds of the server's
    // clock. `deletion_generation` counts every schedule, recall and release
    // of the row, so a job that read an older one changes nothing.
    // `reason`: see Bakkit\Server\Lifecycle\Reason.
    "CREATE TABLE IF NOT EXISTS versions (
        repository_id TEXT NOT NULL,
        commit_seq INTEGER NOT NULL CHECK (commit_seq >= 0),
        version_id TEXT NOT NULL,
        file_id TEXT NOT NULL,
        root_id TEXT NOT NULL,
        kind INTEGER NOT NULL CHECK (kind BETWEEN 0 AND 255),
        manifest_id TEXT NULL,
        reference_digest TEXT NULL,
        upload_id TEXT NOT NULL,
        key_id TEXT NOT NULL,
        received_at TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'retained' CHECK (state IN ('retained', 'pending', 'held', 'purging')),
        deletion_generation INTEGER NOT NULL DEFAULT 0 CHECK (deletion_generation >= 0),
        reason INTEGER NULL CHECK (reason BETWEEN 0 AND 255),
        requested_at INTEGER NULL,
        delay_days INTEGER NULL CHECK (delay_days BETWEEN 0 AND 65535),
        eligible_at INTEGER NULL,
        PRIMARY KEY (repository_id, commit_seq)
    ) STRICT",
    'CREATE UNIQUE INDEX IF NOT EXISTS versions_id ON versions (repository_id, version_id)',
    'CREATE INDEX IF NOT EXISTS versions_file ON versions (repository_id, file_id, commit_seq)',
    'CREATE INDEX IF NOT EXISTS versions_manifest ON versions (repository_id, manifest_id)',
    'CREATE INDEX IF NOT EXISTS versions_state ON versions (state, eligible_at)',
];
