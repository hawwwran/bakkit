<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use Bakkit\Server\Account\Accounts;
use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use Bakkit\Server\ServerState;
use PDO;

/**
 * Brings SQL and the filesystem back together after anything that stopped
 * between them (ADR 0009, section 7). Every step is bounded, safe to repeat
 * and safe to interrupt. Capacity is given back only after the bytes it
 * stood for are gone.
 *
 * It never removes an object that a version ever referred to, nor one that
 * a stored object or an open upload refers to now: collecting data that was
 * committed is the business of deletion protection (ADR 0010), not of this
 * class.
 */
final class Reconciler
{
    /** How long an unreferenced object or an unknown file is left alone. */
    public const GRACE_SECONDS = 86400;

    private const SCRUB_CURSOR = 'reconciler_scrub_cursor';
    private const FILE_CURSOR = 'reconciler_file_cursor';

    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly Accounts $accounts,
        private readonly ObjectStore $store,
        private readonly Usage $usage,
        private readonly Uploads $uploads,
        private readonly ObjectPurge $purge,
        private readonly ServerState $state,
    ) {
    }

    /** @return array<string, int> what one run did, for the cron log and tests */
    public function run(int $batch = 200): array
    {
        return [
            'uploads_expired' => $this->uploads->expire($batch),
            'staging_removed' => $this->removeStrayStaging($batch),
            'orphans_purged' => $this->purgeOrphans($batch),
            ...$this->findMissingFiles($batch),
            'files_removed' => $this->removeUnknownFiles($batch * 10),
        ];
    }

    /** Staging directories whose upload is closed or was never recorded. */
    public function removeStrayStaging(int $limit): int
    {
        $open = $this->pdo->prepare("SELECT 1 FROM uploads WHERE upload_id = ? AND state = 'open'");
        $removed = 0;
        foreach ($this->store->stagedUploads($limit) as $uploadId) {
            $open->execute([$uploadId]);
            if ($open->fetchColumn() === false && $this->store->removeStaging($uploadId)) {
                $removed++;
            }
        }
        return $removed;
    }

    /**
     * Objects no version ever referred to and nothing refers to now: stored
     * by an upload that never committed them, whether their file is still
     * there or was lost. Also finishes purges an earlier run began, its own
     * and the collector's.
     */
    public function purgeOrphans(int $limit): int
    {
        $purged = 0;
        $begun = $this->purge->begun($limit);
        foreach ($begun as $row) {
            $purged += $this->purge->finish($row);
        }

        // Purging a manifest makes orphans of its chunk lists, and those of
        // their chunks: three passes take a whole abandoned file in one run.
        $storedBefore = $this->graceLimit()->format(Database::TIME_FORMAT);
        $budget = $limit - count($begun);
        for ($pass = 0; $pass < 3 && $budget > 0; $pass++) {
            $rows = $this->purge->orphans($storedBefore, $budget);
            if ($rows === []) {
                break;
            }
            $budget -= count($rows);
            foreach ($rows as $row) {
                if ($this->purge->beginOrphan($row, $storedBefore)) {
                    $purged += $this->purge->finish($row);
                }
            }
        }
        return $purged;
    }

    /**
     * Walks the object rows a batch at a time and marks those whose file is
     * gone. The row stays: what was lost must remain visible. A file that
     * is there again, as after an outage of the storage, has its row put
     * back.
     *
     * @return array{objects_missing: int, objects_found_again: int}
     */
    public function findMissingFiles(int $limit): array
    {
        // The cursor is the primary key of the last row looked at.
        $cursor = explode(':', $this->state->get(self::SCRUB_CURSOR) ?? '');
        [$repository, $type, $id] = count($cursor) === 3
            ? [(string) hex2bin($cursor[0]), (int) $cursor[1], (string) hex2bin($cursor[2])]
            : ['', 0, ''];
        $select = $this->pdo->prepare(sprintf(
            "SELECT repository_id, object_type, object_id, size, state FROM objects
              WHERE repository_id > ?
                 OR (repository_id = ? AND (object_type > ? OR (object_type = ? AND object_id > ?)))
              ORDER BY repository_id, object_type, object_id LIMIT %d",
            $limit,
        ));
        $select->execute([$repository, $repository, $type, $type, $id]);
        $rows = $select->fetchAll();
        // Each change names the state it expects: an upload that replaced
        // the object or a purge that began since the read is left alone.
        $mark = $this->pdo->prepare(
            'UPDATE objects SET state = ? WHERE repository_id = ? AND object_type = ? AND object_id = ? AND state = ?'
        );
        $changed = ['missing' => 0, 'stored' => 0];
        $last = '';
        foreach ($rows as $row) {
            $ref = ObjectRef::of((int) $row['object_type'], (string) $row['object_id']);
            $present = $ref !== null && $this->store->size((string) $row['repository_id'], $ref) === (int) $row['size'];
            $becomes = match (true) {
                $row['state'] === 'stored' && !$present => 'missing',
                $row['state'] === 'missing' && $present => 'stored',
                default => null,
            };
            if ($becomes !== null) {
                $mark->execute([$becomes, $row['repository_id'], $row['object_type'], $row['object_id'], $row['state']]);
                $changed[$becomes] += $mark->rowCount();
            }
            $last = bin2hex((string) $row['repository_id']) . ':' . $row['object_type'] . ':' . bin2hex((string) $row['object_id']);
        }
        // A short batch was the end of the table: the next run starts over.
        $this->state->set(self::SCRUB_CURSOR, count($rows) < $limit ? '' : $last);
        return ['objects_missing' => $changed['missing'], 'objects_found_again' => $changed['stored']];
    }

    /**
     * Files under `objects/` that have no row: a publication stopped after
     * its rename and was never acknowledged. Left alone for the grace period,
     * in which a retry of that upload adopts the file.
     */
    public function removeUnknownFiles(int $limit): int
    {
        $after = $this->state->get(self::FILE_CURSOR) ?? '';
        $known = $this->pdo->prepare('SELECT 1 FROM objects WHERE repository_id = ? AND object_type = ? AND object_id = ?');
        $old = $this->graceLimit()->getTimestamp();
        $removed = 0;
        $seen = 0;
        $cursor = '';
        foreach ($this->store->publishedFiles($after) as $cursor => [$repositoryId, $ref, $modified]) {
            $known->execute([$repositoryId, $ref->type, $ref->id]);
            if ($known->fetchColumn() === false && $modified < $old) {
                $removed += $this->removeUnknownFile($repositoryId, $ref);
            }
            if (++$seen === $limit) {
                break;
            }
        }
        $this->state->set(self::FILE_CURSOR, $seen < $limit ? '' : $cursor);
        return $removed;
    }

    /**
     * Looks again under the account's lock: a publication that adopts the
     * file holds that lock from before its rename until its row is committed.
     * Files of a repository the database does not know are left alone.
     */
    private function removeUnknownFile(string $repositoryId, ObjectRef $ref): int
    {
        $owner = $this->pdo->prepare('SELECT account_id FROM repositories WHERE repository_id = ?');
        $owner->execute([$repositoryId]);
        $accountId = $owner->fetchColumn();
        if ($accountId === false) {
            return 0;
        }
        return $this->transaction(function () use ($accountId, $repositoryId, $ref): int {
            $this->accounts->lock((string) $accountId);
            $this->usage->lock((string) $accountId);
            $known = $this->pdo->prepare(
                'SELECT 1 FROM objects WHERE repository_id = ? AND object_type = ? AND object_id = ? FOR UPDATE'
            );
            $known->execute([$repositoryId, $ref->type, $ref->id]);
            return $known->fetchColumn() === false && $this->store->delete($repositoryId, $ref) ? 1 : 0;
        });
    }

    private function graceLimit(): \DateTimeImmutable
    {
        return $this->clock->now()->modify('-' . self::GRACE_SECONDS . ' seconds');
    }

    /**
     * @template T
     * @param \Closure(): T $work
     * @return T
     */
    private function transaction(\Closure $work): mixed
    {
        $this->pdo->beginTransaction();
        try {
            $result = $work();
            $this->pdo->commit();
            return $result;
        } catch (\Throwable $error) {
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }
    }
}
