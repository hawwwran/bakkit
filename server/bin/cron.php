<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/* One bounded cron run; schedule it every few minutes. */

use Bakkit\Server\Account\Services;
use Bakkit\Server\Cron;
use Bakkit\Server\Database;
use Bakkit\Server\RateLimiter;
use Bakkit\Server\ServerState;
use Bakkit\Server\Storage\Services as StorageServices;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

try {
    $clock = new SystemClock();
    $pdo = Database::connect($config);
    $services = new Services($pdo, $clock, $config);
    $limiter = new RateLimiter($pdo, $clock, $config->requestsPerAddressPerMinute, $config->requestsPerMinute);
    $storage = new StorageServices($pdo, $clock, $config, $services);
    (new Cron(new ServerState($pdo, $clock), $clock, $config->serverId, [
        $services->challenges->deleteExpired(...),
        $services->sessions->deleteExpired(...),
        $limiter->deleteOld(...),
        static fn (): int => array_sum($storage->reconciler->run()),
    ]))->run();
} catch (Throwable $error) {
    fwrite(STDERR, 'cron run failed: ' . $error->getMessage() . "\n");
    exit(1);
}
