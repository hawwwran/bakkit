<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Local development stack only. The credentials are dummies that exist
// nowhere but in dev/compose.yaml.
return [
    'server_id' => 'srv_de0000000000000000000000000000de',
    'storage_dir' => '/var/lib/bakkit/storage',
    'database' => [
        'dsn' => 'mysql:host=db;dbname=bakkit;charset=utf8mb4',
        'user' => 'bakkit',
        'password' => 'bakkit-dev-only',
    ],
    'deletion_protection_days' => 30,
];
