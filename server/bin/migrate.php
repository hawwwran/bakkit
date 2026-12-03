<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Applies pending schema migrations, binds the database to the configured
 * server_id and brings the accounts in line with the configuration: new
 * handles get an unclaimed account, changed aliases are applied. Safe to run
 * again at any time. It never removes an account, and it changes nothing
 * when an existing account is missing from the configuration.
 */

use Bakkit\Server\Account\Services;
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

try {
    $accounts = (new Services($pdo, $clock, $config))->sync->apply();
} catch (Throwable $error) {
    fwrite(STDERR, 'accounts were not changed: ' . $error->getMessage() . "\n");
    exit(1);
}
foreach (['created' => 'created account', 'renamed' => 'changed the alias of account'] as $change => $label) {
    foreach ($accounts[$change] as $handle) {
        echo $label, ' ', $handle, "\n";
    }
}
