<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use Bakkit\Server\Account\Services;
use Bakkit\Server\Storage\Services as StorageServices;

/** One cron run with every batch, for bin/cron.php and the cron address (ADR 0014). */
final class CronJob
{
    /**
     * @throws \RuntimeException mid-upgrade, when the database's schema is
     *         not this release's, or when the database is another server's
     * @throws \PDOException
     */
    public static function run(Config $config, Clock $clock, string $serverDir): void
    {
        $pdo = Database::connect($config);
        if (!(new Migrator($pdo, $clock, $serverDir . '/migrations'))->isCurrent()) {
            // This release's batches do not belong to that schema.
            throw new \RuntimeException("the database schema is not this release's; finish the upgrade");
        }
        $services = new Services($pdo, $clock, $config);
        $limiter = new RateLimiter($pdo, $clock, $config->requestsPerAddressPerMinute, $config->requestsPerMinute);
        $storage = new StorageServices($pdo, $clock, $config, $services);
        (new Cron(new ServerState($pdo, $clock), $clock, $config->serverId, [
            static fn (): int => self::applyAccounts($services),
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
    }

    /**
     * New and renamed accounts of the configuration. One that cannot be
     * applied changes nothing and does not stop the rest of the run.
     */
    private static function applyAccounts(Services $services): int
    {
        try {
            $changed = $services->sync->apply();
        } catch (ConfigError $error) {
            error_log('bakkit cron: accounts were not changed: ' . $error->getMessage());
            return 0;
        }
        return count($changed['created']) + count($changed['renamed']);
    }
}
