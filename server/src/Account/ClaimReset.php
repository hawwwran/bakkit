<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Clock;
use Bakkit\Server\Lifecycle\EventKind;
use Bakkit\Server\Lifecycle\Events;
use PDO;

/**
 * The administrator's claim reset (ADR 0008, section 8): the account goes
 * back to unclaimed under the next epoch. The old repository is retired, not
 * removed: its row and envelope stay for the data they protect, and no route
 * serves them under the account again. The data is in quarantine for the
 * deletion-protection delay (ADR 0010, section 7). A closed account becomes
 * claimable again the same way.
 */
final class ClaimReset
{
    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly int $deletionProtectionDays,
        private readonly Accounts $accounts,
        private readonly Repositories $repositories,
        private readonly Keys $keys,
        private readonly Challenges $challenges,
        private readonly Sessions $sessions,
        private readonly Events $events,
    ) {
    }

    /**
     * @return ?string the retired repository ID, null when the account was unclaimed already
     * @throws \RuntimeException for an unknown handle
     */
    public function reset(string $handle): ?string
    {
        $this->pdo->beginTransaction();
        try {
            $found = $this->accounts->byHandle($handle);
            $account = $found === null ? null : $this->accounts->lock($found->accountId);
            if ($account === null) {
                throw new \RuntimeException("no account with the handle \"$handle\"");
            }
            $repositoryId = $account->repositoryId;
            if ($repositoryId !== null) {
                $this->keys->revokeAll($repositoryId);
                $this->sessions->deleteForAccount($account->accountId);
                $this->challenges->deleteForAccount($account->accountId);
                // A closure's purge that has begun goes on: the repository
                // stays `purging` and the collector finishes it as an earlier
                // owner's. Anything else waits out the full delay, since a
                // reset is the administrator's act and still not an
                // immediate deletion.
                if ($account->state !== AccountState::Purging) {
                    $eligibleAt = $this->clock->now()->getTimestamp() + $this->deletionProtectionDays * 86400;
                    $this->repositories->retire($repositoryId, $this->deletionProtectionDays, $eligibleAt);
                    $this->events->record($account->accountId, $repositoryId, EventKind::RepositoryQuarantined, eligibleAt: $eligibleAt);
                }
                $this->accounts->resetClaim($account);
            } elseif ($account->state === AccountState::Closed) {
                // The line that said the account was closed is not the next owner's to read.
                $this->events->deleteForAccountAlone($account->accountId);
                $this->accounts->resetClaim($account);
            }
            $this->pdo->commit();
            return $repositoryId;
        } catch (\Throwable $error) {
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }
    }
}
