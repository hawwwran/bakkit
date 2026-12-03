<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Statements must be safe to run again; see Bakkit\Server\Migrator.
return [
    'CREATE TABLE IF NOT EXISTS server_state (
        name VARCHAR(64) NOT NULL PRIMARY KEY,
        value VARCHAR(255) NOT NULL,
        updated_at DATETIME(6) NOT NULL
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin',
];
