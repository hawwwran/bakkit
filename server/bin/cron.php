<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/* One bounded cron run; schedule it every few minutes. */

use Bakkit\Server\Account\Services;
use Bakkit\Server\Cron;
use Bakkit\Server\Database;
use Bakkit\Server\Migrator;
use Bakkit\Server\RateLimiter;
use Bakkit\Server\ServerState;
use Bakkit\Server\Storage\Services as StorageServices;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

try {
    $clock = new SystemClock();
    $pdo = Database::connect($config);
    if (!(new Migrator($pdo, $clock, $serverDir . '/migrations'))->isCurrent()) {
        // Mid-upgrade: this release's batches do not belong to that schema.
        fwrite(STDERR, "cron run skipped: the database schema is not this release's; finish the upgrade with bin/install.php\n");
        exit(1);
    }
    $services = new Services($pdo, $clock, $config);
    $limiter = new RateLimiter($pdo, $clock, $config->requestsPerAddressPerMinute, $config->requestsPerMinute);
    $storage = new StorageServices($pdo, $clock, $config, $services);
    (new Cron(new ServerState($pdo, $clock), $clock, $config->serverId, [
        $services->challenges->deleteExpired(...),
        $services->sessions->deleteExpired(...),
        $limiter->deleteOld(...),
        static fn (): int => array_sum($storage->reconciler->run()),
        $storage->leases->deleteExpired(...),
        // Nothing of the lifecycle runs while the clock is in doubt: a wrong
        // clock would also schedule and prune by the wrong day.
        static fn (): int => $storage->clockGuard->observe()
            ? array_sum($storage->retention->run()) + array_sum($storage->collector->run())
            : 0,
    ]))->run();
} catch (Throwable $error) {
    fwrite(STDERR, 'cron run failed: ' . $error->getMessage() . "\n");
    exit(1);
}
