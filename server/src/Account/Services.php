<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\Lifecycle\ClockGuard;
use Bakkit\Server\Lifecycle\DeadlineClock;
use Bakkit\Server\Lifecycle\Events;
use Bakkit\Server\ServerState;
use PDO;

/** The one place that wires the account services together, for the API, cron, the admin tool and tests. */
final class Services
{
    public readonly ListedHandles $listed;
    public readonly Accounts $accounts;
    public readonly Repositories $repositories;
    public readonly Keys $keys;
    public readonly Challenges $challenges;
    public readonly Sessions $sessions;
    public readonly Claims $claims;
    public readonly OperationAuthorizer $authorizer;
    public readonly Management $management;
    public readonly Events $events;
    public readonly ClaimReset $claimReset;
    public readonly AccountSync $sync;

    public function __construct(PDO $pdo, Clock $clock, Config $config)
    {
        $serverId = $config->serverIdBytes();
        $this->listed = new ListedHandles($config->accounts);
        $this->accounts = new Accounts($pdo, $clock, $this->listed);
        $this->repositories = new Repositories($pdo, $clock, $this->listed);
        $this->keys = new Keys($pdo, $clock);
        $this->challenges = new Challenges($pdo, $clock);
        $this->sessions = new Sessions($pdo, $clock, $serverId, $this->accounts, $this->keys, $this->challenges);
        $this->claims = new Claims($pdo, $serverId, $this->accounts, $this->repositories, $this->keys);
        $this->authorizer = new OperationAuthorizer($pdo, $serverId, $this->accounts, $this->keys, $this->challenges);
        $this->management = new Management(
            $this->authorizer,
            $this->accounts,
            $this->keys,
            $this->challenges,
            $this->sessions,
        );
        $this->events = new Events($pdo, $clock);
        $this->claimReset = new ClaimReset(
            $pdo,
            new DeadlineClock($clock, new ClockGuard(new ServerState($pdo, $clock), $clock)),
            $config->deletionProtectionDays,
            $this->accounts,
            $this->repositories,
            $this->keys,
            $this->challenges,
            $this->sessions,
            $this->events,
        );
        $this->sync = new AccountSync($pdo, $clock, $this->accounts, $this->listed, $config->accounts, $config->listsAccounts);
    }
}
