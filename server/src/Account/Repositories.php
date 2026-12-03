<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use PDO;

/**
 * Repository identities and their recovery envelopes. A repository ID is
 * used once on a server: the primary key refuses a second claim with it.
 */
final class Repositories
{
    public function __construct(private readonly PDO $pdo, private readonly Clock $clock)
    {
    }

    /** @throws \PDOException with MySQL error 1062 when the ID was used before */
    public function create(string $repositoryId, Account $account, string $envelope): void
    {
        $this->pdo->prepare(
            "INSERT INTO repositories (repository_id, account_id, epoch, envelope, state, created_at)
             VALUES (?, ?, ?, ?, 'active', ?)"
        )->execute([$repositoryId, $account->accountId, $account->epoch, $envelope, $this->now()]);
    }

    /** The envelope of the account's current repository; a retired one is not served. */
    public function envelope(Account $account): ?string
    {
        if ($account->repositoryId === null) {
            return null;
        }
        $statement = $this->pdo->prepare(
            "SELECT envelope FROM repositories WHERE repository_id = ? AND account_id = ? AND state = 'active'"
        );
        $statement->execute([$account->repositoryId, $account->accountId]);
        $envelope = $statement->fetchColumn();
        return $envelope === false ? null : (string) $envelope;
    }

    /** Keeps the row and its envelope for the data they protect. */
    public function retire(string $repositoryId): void
    {
        $this->pdo->prepare("UPDATE repositories SET state = 'retired', retired_at = ? WHERE repository_id = ?")
            ->execute([$this->now(), $repositoryId]);
    }

    private function now(): string
    {
        return $this->clock->now()->format(Database::TIME_FORMAT);
    }
}
