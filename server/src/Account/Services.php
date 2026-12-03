<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use PDO;

/** The one place that wires the account services together, for the API, cron, the admin tool and tests. */
final class Services
{
    public readonly Accounts $accounts;
    public readonly Repositories $repositories;
    public readonly Keys $keys;
    public readonly Challenges $challenges;
    public readonly Sessions $sessions;
    public readonly Claims $claims;
    public readonly Management $management;
    public readonly ClaimReset $claimReset;
    public readonly AccountSync $sync;

    public function __construct(PDO $pdo, Clock $clock, Config $config)
    {
        $serverId = $config->serverIdBytes();
        $this->accounts = new Accounts($pdo, $clock);
        $this->repositories = new Repositories($pdo, $clock);
        $this->keys = new Keys($pdo, $clock);
        $this->challenges = new Challenges($pdo, $clock);
        $this->sessions = new Sessions($pdo, $clock, $serverId, $this->accounts, $this->keys, $this->challenges);
        $this->claims = new Claims($pdo, $serverId, $this->accounts, $this->repositories, $this->keys);
        $this->management = new Management(
            $pdo,
            $serverId,
            $config->deletionProtectionDays,
            $this->accounts,
            $this->keys,
            $this->challenges,
            $this->sessions,
        );
        $this->claimReset = new ClaimReset(
            $pdo,
            $this->accounts,
            $this->repositories,
            $this->keys,
            $this->challenges,
            $this->sessions,
        );
        $this->sync = new AccountSync($pdo, $clock, $this->accounts, $config->accounts);
    }
}
