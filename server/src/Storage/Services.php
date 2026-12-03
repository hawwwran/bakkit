<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use Bakkit\Server\Account\Services as AccountServices;
use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\ServerState;
use PDO;

/** The one place that wires the storage services together, for the API, cron and tests. */
final class Services
{
    public readonly ObjectStore $store;
    public readonly Usage $usage;
    public readonly Uploads $uploads;
    public readonly Versions $versions;
    public readonly Reconciler $reconciler;
    /** @var array<string, int> by account handle */
    public readonly array $quotaBytes;

    /**
     * @param ?\Closure(string): void $step see Uploads; tests only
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
            $accounts->keys,
            $this->store,
            $this->usage,
            $step,
        );
        $this->versions = new Versions($pdo);
        $this->reconciler = new Reconciler(
            $pdo,
            $clock,
            $accounts->accounts,
            $this->store,
            $this->usage,
            $this->uploads,
            new ServerState($pdo, $clock),
        );
    }
}
