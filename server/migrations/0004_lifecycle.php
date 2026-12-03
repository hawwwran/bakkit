<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Version lifecycle, account closure, quarantine, read leases and events (ADR 0010).
// Statements must be safe to run again; see Bakkit\Server\Migrator.
return [
    // `requested_at` and `eligible_at` are Unix seconds of the server's
    // clock. `deletion_generation` counts every schedule, recall and release
    // of the row, so a job that read an older one changes nothing.
    // `reason`: see Bakkit\Server\Lifecycle\Reason.
    "ALTER TABLE versions
        ADD COLUMN IF NOT EXISTS state ENUM('retained', 'pending', 'held', 'purging') NOT NULL DEFAULT 'retained',
        ADD COLUMN IF NOT EXISTS deletion_generation BIGINT UNSIGNED NOT NULL DEFAULT 0,
        ADD COLUMN IF NOT EXISTS reason TINYINT UNSIGNED NULL,
        ADD COLUMN IF NOT EXISTS requested_at BIGINT NULL,
        ADD COLUMN IF NOT EXISTS delay_days SMALLINT UNSIGNED NULL,
        ADD COLUMN IF NOT EXISTS eligible_at BIGINT NULL,
        ADD KEY IF NOT EXISTS versions_state (state, eligible_at)",

    // `committed`: a version has referred to the object, directly or through
    // other objects. Such an object is removed only after a collection has
    // marked it `release_candidate`; losing its references some other way
    // does not make it garbage.
    "ALTER TABLE objects
        ADD COLUMN IF NOT EXISTS committed TINYINT(1) NOT NULL DEFAULT 0,
        ADD COLUMN IF NOT EXISTS release_candidate TINYINT(1) NOT NULL DEFAULT 0,
        ADD KEY IF NOT EXISTS objects_release (release_candidate, repository_id)",
    // Objects committed before this migration: manifests, their children, and the children of those.
    "UPDATE objects o JOIN versions v
        ON v.repository_id = o.repository_id AND v.manifest_id = o.object_id AND o.object_type = 2
       SET o.committed = 1 WHERE o.committed = 0",
    "UPDATE objects o
       JOIN object_references e ON e.repository_id = o.repository_id AND e.child_type = o.object_type AND e.child_id = o.object_id
       JOIN objects p ON p.repository_id = e.repository_id AND p.object_type = e.parent_type AND p.object_id = e.parent_id
        SET o.committed = 1 WHERE o.committed = 0 AND p.committed = 1 AND p.object_type = 2",
    "UPDATE objects o
       JOIN object_references e ON e.repository_id = o.repository_id AND e.child_type = o.object_type AND e.child_id = o.object_id
       JOIN objects p ON p.repository_id = e.repository_id AND p.object_type = e.parent_type AND p.object_id = e.parent_id
        SET o.committed = 1 WHERE o.committed = 0 AND p.committed = 1 AND p.object_type = 3",

    "ALTER TABLE accounts
        MODIFY state ENUM('unclaimed', 'active', 'closure_pending', 'purging', 'closed') NOT NULL,
        ADD COLUMN IF NOT EXISTS closure_generation BIGINT UNSIGNED NOT NULL DEFAULT 0,
        ADD COLUMN IF NOT EXISTS closure_delay_days SMALLINT UNSIGNED NULL,
        ADD COLUMN IF NOT EXISTS closure_eligible_at BIGINT NULL",
    // A closure scheduled before there were deadlines gets the longest
    // delay the configuration allows, counted from this migration.
    "UPDATE accounts
        SET closure_generation = 1, closure_delay_days = 30, closure_eligible_at = UNIX_TIMESTAMP() + 30 * 86400
      WHERE state = 'closure_pending' AND closure_eligible_at IS NULL",

    // A retired repository is in quarantine until `purge_eligible_at`. A
    // purged one keeps its row, without the envelope, so that its ID cannot
    // be claimed again.
    "ALTER TABLE repositories
        MODIFY state ENUM('active', 'retired', 'purging', 'purged') NOT NULL,
        ADD COLUMN IF NOT EXISTS purge_delay_days SMALLINT UNSIGNED NULL,
        ADD COLUMN IF NOT EXISTS purge_eligible_at BIGINT NULL",
    // The same for a repository retired before there was a quarantine.
    "UPDATE repositories SET purge_delay_days = 30, purge_eligible_at = UNIX_TIMESTAMP() + 30 * 86400
      WHERE state = 'retired' AND purge_eligible_at IS NULL",
    // Commit numbers are counted here from now on: version rows are deleted
    // when they are collected, and the highest row no longer says which
    // numbers were used.
    "ALTER TABLE repositories ADD COLUMN IF NOT EXISTS last_commit_seq BIGINT UNSIGNED NOT NULL DEFAULT 0",
    "UPDATE repositories r
        SET r.last_commit_seq = GREATEST(r.last_commit_seq, (
                SELECT COALESCE(MAX(v.commit_seq), 0) FROM versions v WHERE v.repository_id = r.repository_id))",

    // While a lease of a repository is open, nothing of it begins to be
    // collected. `created_at` bounds how long renewals can keep one open.
    "CREATE TABLE IF NOT EXISTS read_leases (
        lease_id BINARY(16) NOT NULL PRIMARY KEY,
        account_id BINARY(16) NOT NULL,
        repository_id BINARY(16) NOT NULL,
        key_id BINARY(16) NOT NULL,
        created_at BIGINT NOT NULL,
        expires_at BIGINT NOT NULL,
        KEY read_leases_repository (repository_id, expires_at),
        KEY read_leases_expiry (expires_at)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    // What happened to an account's data, for clients to show. `kind`: see
    // Bakkit\Server\Lifecycle\EventKind. `version_id` is set when the event
    // is about one version; `version_count` when it sums up several.
    "CREATE TABLE IF NOT EXISTS lifecycle_events (
        event_id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
        account_id BINARY(16) NOT NULL,
        repository_id BINARY(16) NULL,
        kind TINYINT UNSIGNED NOT NULL,
        reason TINYINT UNSIGNED NULL,
        version_id BINARY(16) NULL,
        version_count INT UNSIGNED NOT NULL DEFAULT 0,
        eligible_at BIGINT NULL,
        created_at BIGINT NOT NULL,
        KEY lifecycle_events_account (account_id, event_id)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
];
