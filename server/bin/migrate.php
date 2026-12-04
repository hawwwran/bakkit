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

use Bakkit\Server\Install\DatabaseSetup;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

try {
    $setup = new DatabaseSetup($config, new SystemClock(), $serverDir);
    echo $setup->migrate(), "\n";
} catch (Throwable $error) {
    fwrite(STDERR, 'migration failed: ' . $error->getMessage() . "\n");
    exit(1);
}
try {
    foreach ($setup->syncAccounts() as $line) {
        echo $line, "\n";
    }
} catch (Throwable $error) {
    fwrite(STDERR, 'accounts were not changed: ' . $error->getMessage() . "\n");
    exit(1);
}
