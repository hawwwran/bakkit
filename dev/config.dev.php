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
    // One account per client test that claims one (crates/agent/tests/account_flows.rs);
    // "owner" with the empty alias is the single account of an ordinary server.
    'accounts' => [
        ['handle' => 'owner', 'alias' => ''],
        ['handle' => 'race', 'alias' => 'race'],
        ['handle' => 'replay', 'alias' => 'replay'],
        ['handle' => 'recovery', 'alias' => 'recovery'],
        ['handle' => 'closure', 'alias' => 'closure'],
    ],
    // The verifier and the client tests send bursts from one address.
    'rate_limits' => ['per_address_per_minute' => 100000, 'total_per_minute' => 100000],
];
