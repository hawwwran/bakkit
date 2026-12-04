<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use PDO;

/**
 * Fixed one-minute windows counted in SQL, one per client address and one
 * for all addresses together. It bounds what the routes that work before
 * authentication can cost; it is not what protects the recovery envelope.
 */
final class RateLimiter
{
    private const EVERYONE = 'everyone';

    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly int $perAddressPerMinute,
        private readonly int $totalPerMinute,
    ) {
    }

    /** Counts the request and says whether it is within both limits. */
    public function admit(string $address): bool
    {
        $minute = intdiv($this->clock->now()->getTimestamp(), 60);
        // A request over its address's limit does not count towards the
        // total: one address cannot use up the budget of all the others.
        if ($this->count('address:' . $address, $minute) > $this->perAddressPerMinute) {
            return false;
        }
        return $this->count(self::EVERYONE, $minute) <= $this->totalPerMinute;
    }

    public function secondsUntilNextWindow(): int
    {
        return 60 - $this->clock->now()->getTimestamp() % 60;
    }

    /** Cron: windows that are over. */
    public function deleteOld(): int
    {
        $delete = $this->pdo->prepare('DELETE FROM rate_limits WHERE rowid IN (SELECT rowid FROM rate_limits WHERE minute < ? LIMIT 5000)');
        $delete->execute([intdiv($this->clock->now()->getTimestamp(), 60) - 1]);
        return $delete->rowCount();
    }

    private function count(string $subject, int $minute): int
    {
        // The address is kept as an unkeyed hash only, for about two
        // minutes. That keeps it out of plain sight; it is not anonymous,
        // since the IPv4 space is small enough to hash through.
        $bucket = substr(hash('sha256', $subject, true), 0, 16);
        $this->pdo->prepare(
            'INSERT INTO rate_limits (bucket, minute, requests) VALUES (?, ?, 1)
             ON CONFLICT (bucket, minute) DO UPDATE SET requests = requests + 1'
        )->execute([$bucket, $minute]);
        $select = $this->pdo->prepare('SELECT requests FROM rate_limits WHERE bucket = ? AND minute = ?');
        $select->execute([$bucket, $minute]);
        return (int) $select->fetchColumn();
    }
}
