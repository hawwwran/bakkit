<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Types: see Bakkit\Server\Database.
return [
    'CREATE TABLE IF NOT EXISTS server_state (
        name TEXT NOT NULL PRIMARY KEY,
        value TEXT NOT NULL,
        updated_at TEXT NOT NULL
    ) STRICT',
];
