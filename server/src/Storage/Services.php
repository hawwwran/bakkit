<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use Bakkit\Server\Account\Services as AccountServices;
use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\Lifecycle\AccountClosure;
use Bakkit\Server\Lifecycle\ClockGuard;
use Bakkit\Server\Lifecycle\Collector;
use Bakkit\Server\Lifecycle\DeadlineClock;
use Bakkit\Server\Lifecycle\Events;
use Bakkit\Server\Lifecycle\Footprint;
use Bakkit\Server\Lifecycle\Leases;
use Bakkit\Server\Lifecycle\Retention;
use Bakkit\Server\Lifecycle\VersionLifecycle;
use Bakkit\Server\Lifecycle\VersionOperations;
use Bakkit\Server\ServerState;
use PDO;

/** The one place that wires the storage and lifecycle services together, for the API, cron, the admin tool and tests. */
final class Services
{
    public readonly ObjectStore $store;
    public readonly Usage $usage;
    public readonly Uploads $uploads;
    public readonly Versions $versions;
    public readonly Reconciler $reconciler;
    public readonly ObjectPurge $purge;
    public readonly VersionLifecycle $lifecycle;
    public readonly VersionOperations $versionOperations;
    public readonly AccountClosure $closure;
    public readonly Retention $retention;
    public readonly Collector $collector;
    public readonly Leases $leases;
    public readonly Events $events;
    public readonly ClockGuard $clockGuard;
    public readonly Footprint $footprint;
    /** @var array<string, int> by account handle */
    public readonly array $quotaBytes;

    /**
     * @param ?\Closure(string): void $step see Uploads and Collector; tests only
     * @param ?\Closure(): int $freeBytes see ObjectStore; tests only
     */
    public function __construct(
        PDO $pdo,
        Clock $clock,
        Config $config,
        AccountServices $accounts,
        ?\Closure $step = null,
        ?\Closure $freeBytes = null,
    ) {
        $quotaBytes = [];
        foreach ($config->accounts as $account) {
            $quotaBytes[$account->handle] = $account->quotaBytes;
        }
        $this->quotaBytes = $quotaBytes;
        $this->store = new ObjectStore($config->storageDir, $freeBytes);
        $this->usage = new Usage($pdo);
        $this->uploads = new Uploads(
            $pdo,
            $clock,
            $config->serverIdBytes(),
            $quotaBytes,
            $config->globalStorageLimitBytes,
            $config->operationalReserveBytes,
            $accounts->accounts,
            $accounts->repositories,
            $accounts->keys,
            $this->store,
            $this->usage,
            $step,
        );
        $this->versions = new Versions($pdo);
        $state = new ServerState($pdo, $clock);
        $this->purge = new ObjectPurge($pdo, $accounts->accounts, $this->store, $this->usage);
        $this->reconciler = new Reconciler(
            $pdo,
            $clock,
            $accounts->accounts,
            $this->store,
            $this->usage,
            $this->uploads,
            $this->purge,
            $state,
        );

        $days = $config->deletionProtectionDays;
        $this->events = $accounts->events;
        $this->clockGuard = new ClockGuard($state, $clock);
        $deadlineClock = new DeadlineClock($clock, $this->clockGuard);
        $this->lifecycle = new VersionLifecycle($pdo, $deadlineClock, $days, $config->retentionEnabled);
        $this->versionOperations = new VersionOperations($accounts->authorizer, $this->lifecycle, $this->events);
        $this->closure = new AccountClosure(
            $deadlineClock,
            $days,
            $accounts->authorizer,
            $accounts->accounts,
            $accounts->keys,
            $accounts->sessions,
            $this->uploads,
            $this->lifecycle,
            $this->events,
        );
        $this->retention = new Retention($pdo, $config->retentionEnabled, $accounts->accounts, $accounts->listed, $this->lifecycle, $this->events, $state, $step);
        $this->leases = new Leases($pdo, $clock, $accounts->accounts);
        $this->collector = new Collector(
            $pdo,
            $clock,
            $days,
            $accounts->accounts,
            $accounts->listed,
            $accounts->repositories,
            $accounts->keys,
            $accounts->sessions,
            $accounts->challenges,
            $this->lifecycle,
            $this->leases,
            $this->events,
            $this->clockGuard,
            $this->purge,
            $this->store,
            $this->uploads,
            $this->usage,
            $step,
        );
        $this->footprint = new Footprint($pdo, $this->usage);
    }
}
