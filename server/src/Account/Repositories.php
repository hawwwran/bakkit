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
    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly ListedHandles $listed,
    ) {
    }

    /** @throws \PDOException a UNIQUE constraint failure when the ID was used before */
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

    /**
     * Keeps the row and its envelope for the data they protect, which stays
     * in quarantine until `$eligibleAt` (Unix seconds) at least.
     */
    public function retire(string $repositoryId, int $delayDays, int $eligibleAt): void
    {
        // Only from active: a repository whose removal has begun is not
        // given a new delay.
        $this->pdo->prepare(
            "UPDATE repositories SET state = 'retired', retired_at = ?, purge_delay_days = ?, purge_eligible_at = ?
              WHERE repository_id = ? AND state = 'active'"
        )->execute([$this->now(), $delayDays, $eligibleAt, $repositoryId]);
    }

    /** The last commit number given out, collected or not. */
    public function lastCommitNumber(string $repositoryId): int
    {
        $select = $this->pdo->prepare('SELECT last_commit_seq FROM repositories WHERE repository_id = ?');
        $select->execute([$repositoryId]);
        return (int) $select->fetchColumn();
    }

    /**
     * The next `$count` commit numbers of the repository, for a caller that
     * holds the account's lock. They are counted here and not read off
     * the versions that exist: a version's row is deleted when the version
     * is collected (ADR 0010, section 4), and its number must not come back.
     *
     * @return int the first of them
     */
    public function takeCommitNumbers(string $repositoryId, int $count): int
    {
        $last = $this->lastCommitNumber($repositoryId);
        $this->pdo->prepare('UPDATE repositories SET last_commit_seq = ? WHERE repository_id = ?')
            ->execute([$last + $count, $repositoryId]);
        return $last + 1;
    }

    /**
     * Quarantined repositories of listed accounts whose delay is over, under the delay as it
     * is configured now when that is longer than the one they began with.
     *
     * @return list<array{repository_id: string, account_id: string}>
     */
    public function quarantinesDue(int $protectionDays, int $limit): array
    {
        $now = $this->clock->now()->getTimestamp();
        $select = $this->pdo->prepare(sprintf(
            "SELECT repository_id, account_id FROM repositories
              WHERE state = 'retired' AND purge_eligible_at <= ?
                AND purge_eligible_at + (? - CAST(purge_delay_days AS INTEGER)) * 86400 <= ?
                AND account_id IN (SELECT account_id FROM accounts WHERE %s) LIMIT %d",
            $this->listed->condition('handle'),
            $limit,
        ));
        $select->execute([$now, $protectionDays, $now]);
        return $select->fetchAll();
    }

    /**
     * For a caller that holds the account's lock. From here on the
     * repository's data is being removed and nothing stops that.
     *
     * @param ?string $from the state the repository must be in
     */
    public function beginPurge(string $repositoryId, ?string $from = null): bool
    {
        $update = $this->pdo->prepare(
            "UPDATE repositories SET state = 'purging' WHERE repository_id = ? AND state IN ('active', 'retired') AND (? IS NULL OR state = ?)"
        );
        $update->execute([$repositoryId, $from, $from]);
        return $update->rowCount() === 1;
    }

    /** @return list<array{repository_id: string, account_id: string}> */
    public function purging(int $limit): array
    {
        return $this->pdo->query(sprintf(
            "SELECT repository_id, account_id FROM repositories WHERE state = 'purging' ORDER BY repository_id LIMIT %d",
            $limit,
        ))->fetchAll();
    }

    /**
     * The data is gone. The row stays without its envelope: a repository
     * ID is never used twice on a server.
     */
    public function finishPurge(string $repositoryId): void
    {
        $this->pdo->prepare("UPDATE repositories SET state = 'purged', envelope = '' WHERE repository_id = ? AND state = 'purging'")
            ->execute([$repositoryId]);
    }

    private function now(): string
    {
        return $this->clock->now()->format(Database::TIME_FORMAT);
    }
}
