<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Read leases and lifecycle events (ADR 0010). Types: see Bakkit\Server\Database.
return [
    // While a lease of a repository is open, nothing of it begins to be
    // collected. `created_at` bounds how long renewals can keep one open.
    'CREATE TABLE IF NOT EXISTS read_leases (
        lease_id TEXT NOT NULL PRIMARY KEY,
        account_id TEXT NOT NULL,
        repository_id TEXT NOT NULL,
        key_id TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL
    ) STRICT',
    'CREATE INDEX IF NOT EXISTS read_leases_repository ON read_leases (repository_id, expires_at)',
    'CREATE INDEX IF NOT EXISTS read_leases_expiry ON read_leases (expires_at)',

    // What happened to an account's data, for clients to show. `kind`: see
    // Bakkit\Server\Lifecycle\EventKind. `version_id` is set when the event
    // is about one version; `version_count` when it sums up several. Clients
    // page by `event_id`; AUTOINCREMENT never hands out a number again.
    'CREATE TABLE IF NOT EXISTS lifecycle_events (
        event_id INTEGER PRIMARY KEY AUTOINCREMENT,
        account_id TEXT NOT NULL,
        repository_id TEXT NULL,
        kind INTEGER NOT NULL CHECK (kind BETWEEN 0 AND 255),
        reason INTEGER NULL CHECK (reason BETWEEN 0 AND 255),
        version_id TEXT NULL,
        version_count INTEGER NOT NULL DEFAULT 0 CHECK (version_count BETWEEN 0 AND 4294967295),
        eligible_at INTEGER NULL,
        created_at INTEGER NOT NULL
    ) STRICT',
    'CREATE INDEX IF NOT EXISTS lifecycle_events_account ON lifecycle_events (account_id, event_id)',
];
