<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Clock;
use PDO;

/**
 * The record of what happened to an account's data, kept for clients to
 * read when they next connect (ADR 0010, section 10). The server sends
 * nothing by itself: a client that is offline learns of an event when it
 * asks, and the state of the versions and of the account is the truth an
 * event only points at.
 */
final class Events
{
    public const MAX_PAGE = 200;

    public function __construct(private readonly PDO $pdo, private readonly Clock $clock)
    {
    }

    /** Belongs inside the transaction that made the change it reports. */
    public function record(
        string $accountId,
        ?string $repositoryId,
        EventKind $kind,
        ?Reason $reason = null,
        ?string $versionId = null,
        int $versionCount = 0,
        ?int $eligibleAt = null,
    ): void {
        $this->pdo->prepare(
            'INSERT INTO lifecycle_events
                (account_id, repository_id, kind, reason, version_id, version_count, eligible_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)'
        )->execute([
            $accountId, $repositoryId, $kind->value, $reason?->value, $versionId, $versionCount, $eligibleAt,
            $this->clock->now()->getTimestamp(),
        ]);
    }

    /**
     * Events of the account's current repository and of the account itself.
     *
     * @return list<array<string, mixed>> with `event_id` above `$after`, ascending
     */
    public function page(string $accountId, ?string $repositoryId, int $after, int $limit): array
    {
        $select = $this->pdo->prepare(sprintf(
            'SELECT event_id, kind, reason, version_id, version_count, eligible_at, created_at
               FROM lifecycle_events
              WHERE account_id = ? AND event_id > ? AND (repository_id IS NULL OR repository_id IS ?)
              ORDER BY event_id LIMIT %d',
            max(1, min($limit, self::MAX_PAGE)),
        ));
        $select->execute([$accountId, $after, $repositoryId]);
        return $select->fetchAll();
    }

    /** The newest event `page` serves, or 0 when there is none. */
    public function lastId(string $accountId, ?string $repositoryId): int
    {
        $select = $this->pdo->prepare(
            'SELECT MAX(event_id) FROM lifecycle_events
              WHERE account_id = ? AND (repository_id IS NULL OR repository_id IS ?)'
        );
        $select->execute([$accountId, $repositoryId]);
        return (int) $select->fetchColumn();
    }

    /** Events that belong to no repository and would be served to whoever owns the account next. */
    public function deleteForAccountAlone(string $accountId): void
    {
        $this->pdo->prepare('DELETE FROM lifecycle_events WHERE account_id = ? AND repository_id IS NULL')->execute([$accountId]);
    }

    /** A purged repository's events could be read by nobody any more. */
    public function deleteForRepository(string $repositoryId): void
    {
        $this->pdo->prepare('DELETE FROM lifecycle_events WHERE repository_id = ?')->execute([$repositoryId]);
    }

    /** What a closed account keeps is the one line that says it was closed. */
    public function deleteForClosedAccount(string $accountId): void
    {
        $this->pdo->prepare('DELETE FROM lifecycle_events WHERE account_id = ? AND kind <> ?')
            ->execute([$accountId, EventKind::AccountClosed->value]);
    }
}
