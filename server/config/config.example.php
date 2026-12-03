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
];
