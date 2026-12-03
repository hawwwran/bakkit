<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use PDO;

/**
 * The states of a version and the changes between them (ADR 0010,
 * section 3): retained, pending, held, purging. Every method belongs inside
 * a transaction that holds the account's row lock; the collector takes the
 * same lock before it makes a version unrecoverable, so a recall and a
 * collection of one version happen one after the other.
 *
 * Each change names the state it expects and raises the version's
 * generation. A deadline is written once, when a version becomes pending,
 * and nothing here moves it earlier.
 */
final class VersionLifecycle
{
    private const CLEARED = 'reason = NULL, requested_at = NULL, delay_days = NULL, eligible_at = NULL';

    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly int $protectionDays,
        private readonly bool $retentionEnabled,
    ) {
    }

    /** @return ?array<string, mixed> the row, locked */
    public function find(string $repositoryId, string $versionId): ?array
    {
        $select = $this->pdo->prepare('SELECT * FROM versions WHERE repository_id = ? AND version_id = ? FOR UPDATE');
        $select->execute([$repositoryId, $versionId]);
        $row = $select->fetch();
        return $row === false ? null : $row;
    }

    /** @return int the deadline, Unix seconds; 0 when the version was not retained */
    public function schedule(string $repositoryId, int $commitSeq, Reason $reason): int
    {
        $now = $this->clock->now()->getTimestamp();
        $eligibleAt = $now + $this->protectionDays * 86400;
        $update = $this->pdo->prepare(
            "UPDATE versions
                SET state = 'pending', deletion_generation = deletion_generation + 1,
                    reason = ?, requested_at = ?, delay_days = ?, eligible_at = ?
              WHERE repository_id = ? AND commit_seq = ? AND state = 'retained'"
        );
        $update->execute([$reason->value, $now, $this->protectionDays, $eligibleAt, $repositoryId, $commitSeq]);
        return $update->rowCount() === 1 ? $eligibleAt : 0;
    }

    /** Pending or held, back to the normal history. */
    public function retain(string $repositoryId, int $commitSeq): bool
    {
        return $this->change($repositoryId, $commitSeq, "'pending', 'held'", "state = 'retained', " . self::CLEARED);
    }

    public function hold(string $repositoryId, int $commitSeq): bool
    {
        return $this->change($repositoryId, $commitSeq, "'pending'", "state = 'held', " . self::CLEARED);
    }

    /**
     * Ends a hold. The version goes back to the normal history when the
     * policy keeps it, and otherwise starts a full delay of its own.
     *
     * @param array<string, mixed> $row a held row
     * @return int the new deadline, 0 when the version is retained
     */
    public function release(string $repositoryId, array $row): int
    {
        $commitSeq = (int) $row['commit_seq'];
        if ($this->keeps($repositoryId, (string) $row['file_id'], $commitSeq)) {
            $this->retain($repositoryId, $commitSeq);
            return 0;
        }
        $this->change($repositoryId, $commitSeq, "'held'", "state = 'retained'");
        return $this->schedule($repositoryId, $commitSeq, Reason::Released);
    }

    /**
     * Makes retained the pending versions of a file that the normal history
     * needs again, which happens when the owner asks for the removal of the
     * version that had taken their place. Done in the owner's transaction
     * and not left to the next retention run: that run may come after their
     * deadline.
     *
     * @return int how many
     */
    public function restoreNeeded(string $repositoryId, string $fileId): int
    {
        $restored = 0;
        foreach ($this->review($repositoryId, $fileId)['retain'] as $commitSeq) {
            $restored += (int) $this->retain($repositoryId, $commitSeq);
        }
        return $restored;
    }

    /**
     * What the retention policy asks of one file's versions.
     *
     * @return array{schedule: list<array{seq: int, reason: Reason}>, retain: list<int>}
     */
    public function review(string $repositoryId, string $fileId): array
    {
        $changes = ['schedule' => [], 'retain' => []];
        if (!$this->retentionEnabled) {
            return $changes;
        }
        $rows = $this->rowsOfFile($repositoryId, $fileId);
        $kept = $this->normalHistory($repositoryId, $rows);
        $latest = $rows === [] ? null : $rows[array_key_last($rows)];
        $deleted = $latest !== null && $latest['tombstone'];
        foreach ($rows as $row) {
            $inHistory = isset($kept[$row['seq']]);
            if ($row['state'] === 'retained' && !$inHistory) {
                $changes['schedule'][] = ['seq' => $row['seq'], 'reason' => $deleted ? Reason::SourceDeleted : Reason::Retention];
            } elseif ($row['state'] === 'pending' && $inHistory && !$row['leaving']) {
                $changes['retain'][] = $row['seq'];
            }
        }
        return $changes;
    }

    /**
     * After a closure was cancelled: a version whose deadline passed while
     * the closure kept it is not removed the moment the account is active
     * again. It starts a full delay.
     */
    public function restartOverdue(string $repositoryId): int
    {
        $now = $this->clock->now()->getTimestamp();
        $update = $this->pdo->prepare(
            "UPDATE versions
                SET deletion_generation = deletion_generation + 1, requested_at = ?, delay_days = ?, eligible_at = ?
              WHERE repository_id = ? AND state = 'pending' AND eligible_at <= ?"
        );
        $update->execute([$now, $this->protectionDays, $now + $this->protectionDays * 86400, $repositoryId, $now]);
        return $update->rowCount();
    }

    /**
     * Pending versions of the repository whose deadline has passed, under
     * the delay as it is configured now when that is longer than the one
     * they began with. Locked, in commit order.
     *
     * @return list<array{commit_seq: int, manifest_id: ?string}>
     */
    public function due(string $repositoryId, int $limit): array
    {
        $now = $this->clock->now()->getTimestamp();
        $select = $this->pdo->prepare(sprintf(
            "SELECT commit_seq, manifest_id FROM versions
              WHERE repository_id = ? AND state = 'pending' AND eligible_at <= ? AND requested_at + ? <= ?
              ORDER BY commit_seq LIMIT %d FOR UPDATE",
            $limit,
        ));
        $select->execute([$repositoryId, $now, $this->protectionDays * 86400, $now]);
        return array_map(static fn (array $row): array => [
            'commit_seq' => (int) $row['commit_seq'],
            'manifest_id' => $row['manifest_id'] === null ? null : (string) $row['manifest_id'],
        ], $select->fetchAll());
    }

    /** The step after which a version cannot be recalled. */
    public function beginPurge(string $repositoryId, int $commitSeq): bool
    {
        return $this->change($repositoryId, $commitSeq, "'pending'", "state = 'purging'");
    }

    /**
     * The repository is removed as a whole: none of its versions can be
     * recalled or read from here on, whatever state it was in.
     */
    public function beginPurgeOfRepository(string $repositoryId): void
    {
        $this->pdo->prepare(
            "UPDATE versions SET state = 'purging', deletion_generation = deletion_generation + 1
              WHERE repository_id = ? AND state <> 'purging'"
        )->execute([$repositoryId]);
    }

    /**
     * Repositories with versions whose purge has begun.
     *
     * @return list<array{repository_id: string, account_id: string}>
     */
    public function repositoriesWithPurging(int $limit): array
    {
        return $this->pdo->query(sprintf(
            "SELECT DISTINCT v.repository_id, r.account_id
               FROM versions v JOIN repositories r ON r.repository_id = v.repository_id
              WHERE v.state = 'purging' LIMIT %d",
            $limit,
        ))->fetchAll();
    }

    /**
     * Drops the rows of versions whose purge has begun and whose manifest
     * is gone, or that never had one. For a caller that holds the
     * account's row lock: the statement locks version rows and reads
     * object rows, the other way round from a purge that is deciding
     * about an object.
     */
    public function forgetPurged(string $repositoryId, int $limit): int
    {
        $delete = $this->pdo->prepare(sprintf(
            "DELETE FROM versions
              WHERE repository_id = ? AND state = 'purging'
                AND (manifest_id IS NULL OR NOT EXISTS (
                        SELECT 1 FROM objects o
                         WHERE o.repository_id = versions.repository_id AND o.object_type = 2 AND o.object_id = versions.manifest_id))
              LIMIT %d",
            $limit,
        ));
        $delete->execute([$repositoryId]);
        return $delete->rowCount();
    }

    /** The latest deadline among the repository's pending versions, null when it has none. */
    public function lastDeadline(string $repositoryId): ?int
    {
        $select = $this->pdo->prepare("SELECT MAX(eligible_at) FROM versions WHERE repository_id = ? AND state = 'pending'");
        $select->execute([$repositoryId]);
        $latest = $select->fetchColumn();
        return $latest === null || $latest === false ? null : (int) $latest;
    }

    /** The repository is being purged as a whole and its objects are gone. */
    public function forgetRepository(string $repositoryId): void
    {
        $this->pdo->prepare('DELETE FROM versions WHERE repository_id = ?')->execute([$repositoryId]);
    }

    /** @return array{retained: int, pending: int, held: int, purging: int, next_eligible_at: ?int} */
    public function summary(string $repositoryId): array
    {
        $select = $this->pdo->prepare(
            'SELECT state, COUNT(*) AS versions, MIN(eligible_at) AS earliest FROM versions WHERE repository_id = ? GROUP BY state'
        );
        $select->execute([$repositoryId]);
        $summary = ['retained' => 0, 'pending' => 0, 'held' => 0, 'purging' => 0, 'next_eligible_at' => null];
        foreach ($select->fetchAll() as $row) {
            $summary[(string) $row['state']] = (int) $row['versions'];
            if ($row['state'] === 'pending' && $row['earliest'] !== null) {
                $summary['next_eligible_at'] = (int) $row['earliest'];
            }
        }
        return $summary;
    }

    /**
     * The lifecycle fields of a version as the API gives them.
     *
     * @param array<string, mixed> $row
     * @return array{state: string, reason: ?string, eligible_at: ?int, deletion_generation: int}
     */
    public static function describe(array $row): array
    {
        return [
            'state' => (string) $row['state'],
            'reason' => $row['reason'] === null ? null : Reason::from((int) $row['reason'])->label(),
            'eligible_at' => $row['eligible_at'] === null ? null : (int) $row['eligible_at'],
            'deletion_generation' => (int) $row['deletion_generation'],
        ];
    }

    private function keeps(string $repositoryId, string $fileId, int $commitSeq): bool
    {
        if (!$this->retentionEnabled) {
            return true;
        }
        return isset($this->normalHistory($repositoryId, $this->rowsOfFile($repositoryId, $fileId))[$commitSeq]);
    }

    /**
     * @param list<array{seq: int, at: int, tombstone: bool, leaving: bool, state: string}> $rows
     * @return array<int, true>
     */
    private function normalHistory(string $repositoryId, array $rows): array
    {
        $created = $this->pdo->prepare('SELECT created_at FROM repositories WHERE repository_id = ?');
        $created->execute([$repositoryId]);
        $origin = self::micros((string) $created->fetchColumn());
        return RetentionPolicy::retained($origin, self::micros($this->clock->now()->format(Database::TIME_FORMAT)), $rows);
    }

    /**
     * Every version of the file that can still be read, locked, in commit order.
     *
     * @return list<array{seq: int, at: int, tombstone: bool, leaving: bool, state: string}>
     */
    private function rowsOfFile(string $repositoryId, string $fileId): array
    {
        $select = $this->pdo->prepare(
            "SELECT commit_seq, received_at, kind, state, reason FROM versions
              WHERE repository_id = ? AND file_id = ? AND state <> 'purging' ORDER BY commit_seq FOR UPDATE"
        );
        $select->execute([$repositoryId, $fileId]);
        return array_map(static fn (array $row): array => [
            'seq' => (int) $row['commit_seq'],
            'at' => self::micros((string) $row['received_at']),
            'tombstone' => (int) $row['kind'] !== 1,
            // The owner asked for its removal: the policy looks for another point.
            'leaving' => $row['state'] === 'pending' && (int) $row['reason'] === Reason::Requested->value,
            'state' => (string) $row['state'],
        ], $select->fetchAll());
    }

    private function change(string $repositoryId, int $commitSeq, string $from, string $set): bool
    {
        $update = $this->pdo->prepare(
            "UPDATE versions SET deletion_generation = deletion_generation + 1, $set
              WHERE repository_id = ? AND commit_seq = ? AND state IN ($from)"
        );
        $update->execute([$repositoryId, $commitSeq]);
        return $update->rowCount() === 1;
    }

    private static function micros(string $datetime): int
    {
        $time = \DateTimeImmutable::createFromFormat(Database::TIME_FORMAT, $datetime, new \DateTimeZone('UTC'));
        if ($time === false) {
            throw new \RuntimeException('a stored time is not in the database format');
        }
        return $time->getTimestamp() * 1_000_000 + (int) $time->format('u');
    }
}
