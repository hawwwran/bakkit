<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use PDO;

/** Reads and state changes of `accounts`. Rows are created by AccountSync only. */
final class Accounts
{
    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly ListedHandles $listed,
    ) {
    }

    public function byAlias(string $alias): ?Account
    {
        return $this->one('SELECT * FROM accounts WHERE alias = ?', $alias);
    }

    public function byId(string $accountId): ?Account
    {
        return $this->one('SELECT * FROM accounts WHERE account_id = ?', $accountId);
    }

    public function byHandle(string $handle): ?Account
    {
        return $this->one('SELECT * FROM accounts WHERE handle = ?', $handle);
    }

    /**
     * Reads the row inside the surrounding transaction: what the rest of
     * the code calls holding the account's lock. The transaction holds the
     * database's write lock (see Database), so every change of one
     * account's state happens after the other.
     */
    public function lock(string $accountId): ?Account
    {
        return $this->one('SELECT * FROM accounts WHERE account_id = ?', $accountId);
    }

    /** @return list<Account> ordered by handle */
    public function all(): array
    {
        $rows = $this->pdo->query('SELECT * FROM accounts ORDER BY handle')->fetchAll();
        return array_map(Account::fromRow(...), $rows);
    }

    /**
     * The one statement that decides a claim: of any number of concurrent
     * claimants exactly one changes the row.
     */
    public function claim(Account $account, string $repositoryId, string $idempotencyId, string $claimRequest): bool
    {
        $statement = $this->pdo->prepare(
            "UPDATE accounts
                SET state = 'active', repository_id = ?, claim_idempotency_id = ?, claim_request = ?,
                    generation = generation + 1, updated_at = ?
              WHERE account_id = ? AND state = 'unclaimed' AND epoch = ?"
        );
        $statement->execute([
            $repositoryId, $idempotencyId, $claimRequest, $this->now(), $account->accountId, $account->epoch,
        ]);
        return $statement->rowCount() === 1;
    }

    /**
     * For a locked, active row. Every lifecycle change raises the
     * generation; each closure has its own number as well.
     *
     * @param int $eligibleAt Unix seconds before which nothing of the account is removed
     */
    public function scheduleClosure(Account $account, int $delayDays, int $eligibleAt): int
    {
        $this->pdo->prepare(
            "UPDATE accounts
                SET state = 'closure_pending', closure_scheduled_at = ?, closure_delay_days = ?, closure_eligible_at = ?,
                    closure_generation = closure_generation + 1, generation = generation + 1, updated_at = ?
              WHERE account_id = ?"
        )->execute([$this->now(), $delayDays, $eligibleAt, $this->now(), $account->accountId]);
        return $account->generation + 1;
    }

    /** For a locked row whose closure is pending. */
    public function cancelClosure(Account $account): int
    {
        $this->pdo->prepare(
            "UPDATE accounts
                SET state = 'active', closure_scheduled_at = NULL, closure_delay_days = NULL, closure_eligible_at = NULL,
                    generation = generation + 1, updated_at = ?
              WHERE account_id = ?"
        )->execute([$this->now(), $account->accountId]);
        return $account->generation + 1;
    }

    /** For a locked row whose closure delay is over: from here on nothing cancels it. */
    public function beginPurge(Account $account): void
    {
        $this->pdo->prepare(
            "UPDATE accounts SET state = 'purging', generation = generation + 1, updated_at = ? WHERE account_id = ?"
        )->execute([$this->now(), $account->accountId]);
    }

    /**
     * For a locked row whose data is gone. The row stays as the marker that
     * keeps the alias from being claimed by whoever comes next.
     */
    public function close(Account $account): void
    {
        $this->pdo->prepare(
            "UPDATE accounts
                SET state = 'closed', repository_id = NULL, claim_idempotency_id = NULL, claim_request = NULL,
                    generation = generation + 1, updated_at = ?
              WHERE account_id = ?"
        )->execute([$this->now(), $account->accountId]);
    }

    /** For a locked row: the set of keys changed. */
    public function raiseGeneration(Account $account): int
    {
        $this->pdo->prepare('UPDATE accounts SET generation = generation + 1, updated_at = ? WHERE account_id = ?')
            ->execute([$this->now(), $account->accountId]);
        return $account->generation + 1;
    }

    /** For a locked row, claimed or closed: back to unclaimed under the next epoch. */
    public function resetClaim(Account $account): void
    {
        $this->pdo->prepare(
            "UPDATE accounts
                SET state = 'unclaimed', epoch = epoch + 1, generation = generation + 1, repository_id = NULL,
                    claim_idempotency_id = NULL, claim_request = NULL, closure_scheduled_at = NULL,
                    closure_delay_days = NULL, closure_eligible_at = NULL, updated_at = ?
              WHERE account_id = ?"
        )->execute([$this->now(), $account->accountId]);
    }

    /**
     * Listed accounts whose closure delay is over, under the delay as it is
     * configured now when that is longer than the one they began with.
     *
     * @return list<string> account IDs
     */
    public function closuresDue(int $protectionDays, int $limit): array
    {
        $now = $this->clock->now()->getTimestamp();
        $select = $this->pdo->prepare(sprintf(
            "SELECT account_id FROM accounts
              WHERE state = 'closure_pending' AND closure_eligible_at <= ?
                AND closure_eligible_at + (? - CAST(closure_delay_days AS INTEGER)) * 86400 <= ? AND %s LIMIT %d",
            $this->listed->condition('handle'),
            $limit,
        ));
        $select->execute([$now, $protectionDays, $now]);
        return array_map(strval(...), $select->fetchAll(\PDO::FETCH_COLUMN));
    }

    private function one(string $sql, string $argument): ?Account
    {
        $statement = $this->pdo->prepare($sql);
        $statement->execute([$argument]);
        $row = $statement->fetch();
        return $row === false ? null : Account::fromRow($row);
    }

    private function now(): string
    {
        return $this->clock->now()->format(Database::TIME_FORMAT);
    }
}
