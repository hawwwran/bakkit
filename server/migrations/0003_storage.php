<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Objects, their reference graph, uploads, versions and accounting (ADR 0009).
// Statements must be safe to run again; see Bakkit\Server\Migrator.
return [
    // `subject` is an account ID, or sixteen zero bytes for the whole server.
    "CREATE TABLE IF NOT EXISTS storage_usage (
        subject BINARY(16) NOT NULL PRIMARY KEY,
        stored_bytes BIGINT UNSIGNED NOT NULL,
        reserved_bytes BIGINT UNSIGNED NOT NULL
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
    "INSERT IGNORE INTO storage_usage (subject, stored_bytes, reserved_bytes) VALUES (REPEAT(CHAR(0), 16), 0, 0)",

    // One row per published object. `size` and `sha256` describe the
    // ciphertext file; `reference_digest` is D(object) of ADR 0009, section 2.
    "CREATE TABLE IF NOT EXISTS objects (
        repository_id BINARY(16) NOT NULL,
        object_type TINYINT UNSIGNED NOT NULL,
        object_id VARBINARY(32) NOT NULL,
        size INT UNSIGNED NOT NULL,
        sha256 BINARY(32) NOT NULL,
        reference_digest BINARY(32) NOT NULL,
        state ENUM('stored', 'purging', 'missing') NOT NULL,
        stored_at DATETIME(6) NOT NULL,
        PRIMARY KEY (repository_id, object_type, object_id),
        KEY objects_state (state, stored_at)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    // Edges of the graph, one per distinct pair. Rows exist only while the
    // parent is published.
    "CREATE TABLE IF NOT EXISTS object_references (
        repository_id BINARY(16) NOT NULL,
        parent_type TINYINT UNSIGNED NOT NULL,
        parent_id VARBINARY(32) NOT NULL,
        child_type TINYINT UNSIGNED NOT NULL,
        child_id VARBINARY(32) NOT NULL,
        PRIMARY KEY (repository_id, parent_type, parent_id, child_type, child_id),
        KEY object_references_child (repository_id, child_type, child_id)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    // `expires_at` is Unix seconds. `commit_request` is the SHA-256 of the
    // accepted commit's signed bytes, for idempotent retries.
    "CREATE TABLE IF NOT EXISTS uploads (
        upload_id BINARY(16) NOT NULL PRIMARY KEY,
        account_id BINARY(16) NOT NULL,
        repository_id BINARY(16) NOT NULL,
        key_id BINARY(16) NOT NULL,
        state ENUM('open', 'committed', 'aborted') NOT NULL,
        reserved_bytes BIGINT UNSIGNED NOT NULL,
        object_count INT UNSIGNED NOT NULL,
        commit_request BINARY(32) NULL,
        signature BINARY(64) NULL,
        first_commit_seq BIGINT UNSIGNED NULL,
        version_count INT UNSIGNED NULL,
        created_at DATETIME(6) NOT NULL,
        expires_at BIGINT NOT NULL,
        closed_at DATETIME(6) NULL,
        KEY uploads_state (state, expires_at)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    // What an open upload planned; removed when the upload closes. A row
    // keeps its object from being collected as an orphan. `children` is the
    // declared references, each as one type byte and the ID.
    "CREATE TABLE IF NOT EXISTS upload_objects (
        upload_id BINARY(16) NOT NULL,
        object_type TINYINT UNSIGNED NOT NULL,
        object_id VARBINARY(32) NOT NULL,
        repository_id BINARY(16) NOT NULL,
        size INT UNSIGNED NOT NULL,
        sha256 BINARY(32) NOT NULL,
        reference_digest BINARY(32) NOT NULL,
        children MEDIUMBLOB NOT NULL,
        state ENUM('planned', 'stored') NOT NULL,
        PRIMARY KEY (upload_id, object_type, object_id),
        KEY upload_objects_object (repository_id, object_type, object_id)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    // `kind` 1 is content (version_id is the manifest's ID), 2 a tombstone.
    // `commit_seq` counts per repository and orders every later decision.
    "CREATE TABLE IF NOT EXISTS versions (
        repository_id BINARY(16) NOT NULL,
        commit_seq BIGINT UNSIGNED NOT NULL,
        version_id BINARY(16) NOT NULL,
        file_id BINARY(16) NOT NULL,
        root_id BINARY(16) NOT NULL,
        kind TINYINT UNSIGNED NOT NULL,
        manifest_id BINARY(16) NULL,
        reference_digest BINARY(32) NULL,
        upload_id BINARY(16) NOT NULL,
        key_id BINARY(16) NOT NULL,
        received_at DATETIME(6) NOT NULL,
        PRIMARY KEY (repository_id, commit_seq),
        UNIQUE KEY versions_id (repository_id, version_id),
        KEY versions_file (repository_id, file_id, commit_seq),
        KEY versions_manifest (repository_id, manifest_id)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
];
