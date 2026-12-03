<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/* One bounded cron run; schedule it every few minutes. */

use Bakkit\Server\Cron;
use Bakkit\Server\Database;
use Bakkit\Server\ServerState;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

try {
    $clock = new SystemClock();
    (new Cron(new ServerState(Database::connect($config), $clock), $clock, $config->serverId))->run();
} catch (Throwable $error) {
    fwrite(STDERR, 'cron run failed: ' . $error->getMessage() . "\n");
    exit(1);
}
