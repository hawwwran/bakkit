<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Accounts, repositories, keys, challenges and sessions (ADR 0008).
// Statements must be safe to run again; see Bakkit\Server\Migrator.
return [
    // `handle` ties a row to its configuration entry and never changes;
    // `alias` is the public name and may (it is wider than an alias so that
    // a rename can park a placeholder in it). `claim_request` is the SHA-256
    // of the accepted claim's signed bytes, for idempotent retries.
    // `expires_at` columns below are Unix seconds: the same integer is part
    // of the signed bytes.
    "CREATE TABLE IF NOT EXISTS accounts (
        account_id BINARY(16) NOT NULL PRIMARY KEY,
        handle VARCHAR(32) NOT NULL,
        alias VARCHAR(40) NOT NULL,
        state ENUM('unclaimed', 'active', 'closure_pending') NOT NULL,
        epoch BIGINT UNSIGNED NOT NULL,
        generation BIGINT UNSIGNED NOT NULL,
        repository_id BINARY(16) NULL,
        claim_idempotency_id BINARY(16) NULL,
        claim_request BINARY(32) NULL,
        closure_scheduled_at DATETIME(6) NULL,
        created_at DATETIME(6) NOT NULL,
        updated_at DATETIME(6) NOT NULL,
        UNIQUE KEY accounts_handle (handle),
        UNIQUE KEY accounts_alias (alias)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    // One row per repository identity ever claimed on this server. A retired
    // row keeps its envelope for the data it protects and is never served
    // under the account again.
    "CREATE TABLE IF NOT EXISTS repositories (
        repository_id BINARY(16) NOT NULL PRIMARY KEY,
        account_id BINARY(16) NOT NULL,
        epoch BIGINT UNSIGNED NOT NULL,
        envelope VARBINARY(512) NOT NULL,
        state ENUM('active', 'retired') NOT NULL,
        created_at DATETIME(6) NOT NULL,
        retired_at DATETIME(6) NULL,
        KEY repositories_account (account_id, state)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    "CREATE TABLE IF NOT EXISTS account_keys (
        repository_id BINARY(16) NOT NULL,
        key_id BINARY(16) NOT NULL,
        role TINYINT UNSIGNED NOT NULL,
        public_key BINARY(32) NOT NULL,
        state ENUM('active', 'revoked') NOT NULL,
        created_at DATETIME(6) NOT NULL,
        revoked_at DATETIME(6) NULL,
        PRIMARY KEY (repository_id, key_id)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    "CREATE TABLE IF NOT EXISTS challenges (
        challenge_id BINARY(16) NOT NULL PRIMARY KEY,
        account_id BINARY(16) NOT NULL,
        repository_id BINARY(16) NOT NULL,
        epoch BIGINT UNSIGNED NOT NULL,
        key_id BINARY(16) NOT NULL,
        purpose TINYINT UNSIGNED NOT NULL,
        scope TINYINT UNSIGNED NOT NULL,
        nonce BINARY(32) NOT NULL,
        expires_at BIGINT NOT NULL,
        consumed_at DATETIME(6) NULL,
        KEY challenges_key (repository_id, key_id),
        KEY challenges_expiry (expires_at)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    // Only the SHA-256 of a session token is stored.
    "CREATE TABLE IF NOT EXISTS sessions (
        token_hash BINARY(32) NOT NULL PRIMARY KEY,
        account_id BINARY(16) NOT NULL,
        repository_id BINARY(16) NOT NULL,
        epoch BIGINT UNSIGNED NOT NULL,
        key_id BINARY(16) NOT NULL,
        scope TINYINT UNSIGNED NOT NULL,
        created_at DATETIME(6) NOT NULL,
        expires_at BIGINT NOT NULL,
        KEY sessions_key (repository_id, key_id),
        KEY sessions_expiry (expires_at)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",

    // Fixed one-minute windows. `bucket` is a truncated hash of the client
    // address (or of the name of the shared window); `minute` is Unix time
    // divided by 60. Cron deletes windows that are over.
    "CREATE TABLE IF NOT EXISTS rate_limits (
        bucket BINARY(16) NOT NULL,
        minute BIGINT NOT NULL,
        requests INT UNSIGNED NOT NULL,
        PRIMARY KEY (bucket, minute),
        KEY rate_limits_minute (minute)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
];
