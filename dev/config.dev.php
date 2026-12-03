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
    'storage' => ['global_limit_bytes' => 8 << 30, 'operational_reserve_bytes' => 256 << 20],
    // One account per client test that claims one (crates/agent/tests/account_flows.rs
    // and storage_flows.rs) and one for the command line check of scripts/verify;
    // "owner" with the empty alias is the single account of an ordinary server.
    'accounts' => [
        ['handle' => 'owner', 'alias' => ''],
        ['handle' => 'race', 'alias' => 'race'],
        ['handle' => 'replay', 'alias' => 'replay'],
        ['handle' => 'recovery', 'alias' => 'recovery'],
        ['handle' => 'closure', 'alias' => 'closure'],
        ['handle' => 'backup', 'alias' => 'backup'],
        ['handle' => 'quota', 'alias' => 'quota', 'quota_bytes' => 4 << 20],
        ['handle' => 'canary', 'alias' => 'canary'],
        ['handle' => 'empty', 'alias' => 'empty'],
        ['handle' => 'resave', 'alias' => 'resave'],
        ['handle' => 'lifecycle', 'alias' => 'lifecycle'],
        ['handle' => 'exit', 'alias' => 'exit'],
        ['handle' => 'cli', 'alias' => 'cli'],
    ],
    // The verifier and the client tests send bursts from one address.
    'rate_limits' => ['per_address_per_minute' => 100000, 'total_per_minute' => 100000],
];
