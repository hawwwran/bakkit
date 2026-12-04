<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/* One bounded cron run; schedule it every 15 minutes or more often. */

use Bakkit\Server\CronJob;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

try {
    CronJob::run($config, new SystemClock(), $serverDir);
} catch (Throwable $error) {
    fwrite(STDERR, 'cron run failed: ' . $error->getMessage() . "\n");
    exit(1);
}
