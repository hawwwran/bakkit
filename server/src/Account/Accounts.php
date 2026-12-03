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
    public function __construct(private readonly PDO $pdo, private readonly Clock $clock)
    {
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
     * Reads the row and holds it until the surrounding transaction ends, so
     * every change of one account's state happens after the other.
     */
    public function lock(string $accountId): ?Account
    {
        return $this->one('SELECT * FROM accounts WHERE account_id = ? FOR UPDATE', $accountId);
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

    /** For a locked row. Every lifecycle change raises the generation. */
    public function setState(Account $account, AccountState $state): int
    {
        $this->pdo->prepare(
            'UPDATE accounts
                SET state = ?, closure_scheduled_at = ?, generation = generation + 1, updated_at = ?
              WHERE account_id = ?'
        )->execute([
            $state->value,
            $state === AccountState::ClosurePending ? $this->now() : null,
            $this->now(),
            $account->accountId,
        ]);
        return $account->generation + 1;
    }

    /** For a locked row: the set of keys changed. */
    public function raiseGeneration(Account $account): int
    {
        $this->pdo->prepare('UPDATE accounts SET generation = generation + 1, updated_at = ? WHERE account_id = ?')
            ->execute([$this->now(), $account->accountId]);
        return $account->generation + 1;
    }

    /** For a locked row: back to unclaimed under the next epoch. */
    public function resetClaim(Account $account): void
    {
        $this->pdo->prepare(
            "UPDATE accounts
                SET state = 'unclaimed', epoch = epoch + 1, generation = generation + 1, repository_id = NULL,
                    claim_idempotency_id = NULL, claim_request = NULL, closure_scheduled_at = NULL, updated_at = ?
              WHERE account_id = ?"
        )->execute([$this->now(), $account->accountId]);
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
