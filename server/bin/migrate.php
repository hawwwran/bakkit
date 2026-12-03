<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Applies pending schema migrations and binds the database to the configured
 * server_id. Safe to run again at any time.
 */

use Bakkit\Server\Database;
use Bakkit\Server\Migrator;
use Bakkit\Server\ServerState;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

try {
    $clock = new SystemClock();
    $pdo = Database::connect($config);
    $migrator = new Migrator($pdo, $clock, $serverDir . '/migrations');
    $applied = $migrator->migrate();
    $storedId = (new ServerState($pdo, $clock))->setOnce(ServerState::SERVER_ID, $config->serverId);
} catch (Throwable $error) {
    fwrite(STDERR, 'migration failed: ' . $error->getMessage() . "\n");
    exit(1);
}
if ($storedId !== $config->serverId) {
    // A different server_id means this configuration and this database do not
    // belong together; serving would mix two servers' state.
    fwrite(STDERR, "this database was initialized for another server_id\n");
    exit(1);
}
echo $applied === [] ? 'schema is up to date' : 'applied migrations: ' . implode(', ', $applied);
echo ' (version ', $migrator->currentVersion(), ")\n";
