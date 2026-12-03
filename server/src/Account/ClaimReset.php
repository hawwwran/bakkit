<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use PDO;

/**
 * The administrator's claim reset (ADR 0008, section 8): the account goes
 * back to unclaimed under the next epoch. The old repository is retired, not
 * removed: its row and envelope stay for the data they protect, and no route
 * serves them under the account again.
 */
final class ClaimReset
{
    public function __construct(
        private readonly PDO $pdo,
        private readonly Accounts $accounts,
        private readonly Repositories $repositories,
        private readonly Keys $keys,
        private readonly Challenges $challenges,
        private readonly Sessions $sessions,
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
                $this->repositories->retire($repositoryId);
                $this->accounts->resetClaim($account);
            }
            $this->pdo->commit();
            return $repositoryId;
        } catch (\Throwable $error) {
            $this->pdo->rollBack();
            throw $error;
        }
    }
}
