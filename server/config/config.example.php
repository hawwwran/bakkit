<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Copy to config.php (or point the BAKKIT_CONFIG environment variable at a
 * file outside the web root) and fill in. Never commit the real file.
 */
return [
    // Generate once and never change: php -r 'echo "srv_", bin2hex(random_bytes(16)), "\n";'
    'server_id' => 'srv_00000000000000000000000000000000',

    // Absolute path outside the directory the web server publishes.
    'storage_dir' => '/home/example/private/bakkit-data',

    'database' => [
        'dsn' => 'mysql:host=localhost;dbname=bakkit;charset=utf8mb4',
        'user' => 'bakkit',
        'password' => '',
    ],

    // Days before any committed data may be physically removed: 14 to 30.
    'deletion_protection_days' => 30,

    // Who may have an account. Leave this out for a single-user server: it
    // then has one account with the handle "owner" and the empty alias.
    //
    // `handle` ties an entry to its account for good; never change it.
    // `alias` is the public name people type and may change: after editing,
    // run bin/migrate.php. To give the single account a name later, list it
    // with the handle "owner". An account cannot be removed by deleting its
    // entry: the server refuses to serve until the entry is back.
    //
    // 'accounts' => [
    //     ['handle' => 'owner', 'alias' => 'me'],
    //     ['handle' => 'karel', 'alias' => 'karel', 'claimable' => true],
    // ],

    // Requests per minute to the routes that work before authentication
    // (account lookup, envelope, challenge, claim, session): per client
    // address and for all addresses together. These are the defaults.
    //
    // 'rate_limits' => ['per_address_per_minute' => 60, 'total_per_minute' => 600],
];
