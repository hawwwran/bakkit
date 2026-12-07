<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Administrator commands (src/Admin/AdminCommands.php). Command line only:
 * no route performs any of them.
 *
 *   php bin/admin.php accounts
 *   php bin/admin.php reset-claim HANDLE --yes
 *   php bin/admin.php accept-clock --yes
 */

use Bakkit\Server\Admin\AdminCommands;
use Bakkit\Server\Admin\AdminRefusal;
use Bakkit\Server\Database;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

try {
    $commands = new AdminCommands(Database::connect($config), new SystemClock(), $config, $serverDir . '/migrations');
    $done = $commands->run(array_slice($argv, 1));
    if ($done !== '') {
        echo $done, "\n";
    }
} catch (AdminRefusal $refusal) {
    $said = $refusal->getCode() === 2 ? 'usage: admin.php ' . AdminCommands::USAGE : 'admin command refused: ' . $refusal->getMessage();
    fwrite(STDERR, "$said\n");
    exit($refusal->getCode());
} catch (Throwable $error) {
    fwrite(STDERR, 'admin command failed: ' . $error->getMessage() . "\n");
    exit(1);
}
