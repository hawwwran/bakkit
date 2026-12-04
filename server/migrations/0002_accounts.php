<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Accounts, repositories, keys, challenges and sessions (ADR 0008), with the
// closure and quarantine columns of ADR 0010. Types: see Bakkit\Server\Database.
return [
    // `handle` ties a row to its configuration entry and never changes;
    // `alias` is the public name and may (it is wider than an alias so that
    // a rename can park a placeholder in it). `claim_request` is the SHA-256
    // of the accepted claim's signed bytes, for idempotent retries.
    // `expires_at` and `*_eligible_at` columns below are Unix seconds of the
    // server's clock: the same integer is part of the signed bytes.
    "CREATE TABLE IF NOT EXISTS accounts (
        account_id TEXT NOT NULL PRIMARY KEY,
        handle TEXT NOT NULL,
        alias TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('unclaimed', 'active', 'closure_pending', 'purging', 'closed')),
        epoch INTEGER NOT NULL CHECK (epoch >= 0),
        generation INTEGER NOT NULL CHECK (generation >= 0),
        repository_id TEXT NULL,
        claim_idempotency_id TEXT NULL,
        claim_request TEXT NULL,
        closure_scheduled_at TEXT NULL,
        closure_generation INTEGER NOT NULL DEFAULT 0 CHECK (closure_generation >= 0),
        closure_delay_days INTEGER NULL CHECK (closure_delay_days BETWEEN 0 AND 65535),
        closure_eligible_at INTEGER NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    ) STRICT",
    'CREATE UNIQUE INDEX IF NOT EXISTS accounts_handle ON accounts (handle)',
    'CREATE UNIQUE INDEX IF NOT EXISTS accounts_alias ON accounts (alias)',

    // One row per repository identity ever claimed on this server. A retired
    // row keeps its envelope for the data it protects and is never served
    // under the account again. A retired repository is in quarantine until
    // `purge_eligible_at`. A purged one keeps its row, without the envelope,
    // so that its ID cannot be claimed again. Commit numbers are counted in
    // `last_commit_seq`: version rows are deleted when they are collected,
    // and the highest row no longer says which numbers were used.
    "CREATE TABLE IF NOT EXISTS repositories (
        repository_id TEXT NOT NULL PRIMARY KEY,
        account_id TEXT NOT NULL,
        epoch INTEGER NOT NULL CHECK (epoch >= 0),
        envelope TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('active', 'retired', 'purging', 'purged')),
        purge_delay_days INTEGER NULL CHECK (purge_delay_days BETWEEN 0 AND 65535),
        purge_eligible_at INTEGER NULL,
        last_commit_seq INTEGER NOT NULL DEFAULT 0 CHECK (last_commit_seq >= 0),
        created_at TEXT NOT NULL,
        retired_at TEXT NULL
    ) STRICT",
    'CREATE INDEX IF NOT EXISTS repositories_account ON repositories (account_id, state)',

    "CREATE TABLE IF NOT EXISTS account_keys (
        repository_id TEXT NOT NULL,
        key_id TEXT NOT NULL,
        role INTEGER NOT NULL CHECK (role BETWEEN 0 AND 255),
        public_key TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('active', 'revoked')),
        created_at TEXT NOT NULL,
        revoked_at TEXT NULL,
        PRIMARY KEY (repository_id, key_id)
    ) STRICT",

    'CREATE TABLE IF NOT EXISTS challenges (
        challenge_id TEXT NOT NULL PRIMARY KEY,
        account_id TEXT NOT NULL,
        repository_id TEXT NOT NULL,
        epoch INTEGER NOT NULL CHECK (epoch >= 0),
        key_id TEXT NOT NULL,
        purpose INTEGER NOT NULL CHECK (purpose BETWEEN 0 AND 255),
        scope INTEGER NOT NULL CHECK (scope BETWEEN 0 AND 255),
        nonce TEXT NOT NULL,
        expires_at INTEGER NOT NULL,
        consumed_at TEXT NULL
    ) STRICT',
    'CREATE INDEX IF NOT EXISTS challenges_key ON challenges (repository_id, key_id)',
    'CREATE INDEX IF NOT EXISTS challenges_expiry ON challenges (expires_at)',

    // Only the SHA-256 of a session token is stored.
    'CREATE TABLE IF NOT EXISTS sessions (
        token_hash TEXT NOT NULL PRIMARY KEY,
        account_id TEXT NOT NULL,
        repository_id TEXT NOT NULL,
        epoch INTEGER NOT NULL CHECK (epoch >= 0),
        key_id TEXT NOT NULL,
        scope INTEGER NOT NULL CHECK (scope BETWEEN 0 AND 255),
        created_at TEXT NOT NULL,
        expires_at INTEGER NOT NULL
    ) STRICT',
    'CREATE INDEX IF NOT EXISTS sessions_key ON sessions (repository_id, key_id)',
    'CREATE INDEX IF NOT EXISTS sessions_expiry ON sessions (expires_at)',

    // Fixed one-minute windows. `bucket` is a truncated hash of the client
    // address (or of the name of the shared window); `minute` is Unix time
    // divided by 60. Cron deletes windows that are over.
    'CREATE TABLE IF NOT EXISTS rate_limits (
        bucket TEXT NOT NULL,
        minute INTEGER NOT NULL,
        requests INTEGER NOT NULL CHECK (requests BETWEEN 0 AND 4294967295),
        PRIMARY KEY (bucket, minute)
    ) STRICT',
    'CREATE INDEX IF NOT EXISTS rate_limits_minute ON rate_limits (minute)',
];
