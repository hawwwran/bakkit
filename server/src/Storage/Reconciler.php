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
 * It never removes an object that a version, a stored object or an open
 * upload refers to: collecting data that was ever committed is the business
 * of deletion protection, not of this class.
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
     * Objects that nothing refers to: stored by an upload that never
     * committed them, whether their file is still there or was lost. Also
     * finishes purges an earlier run began.
     */
    public function purgeOrphans(int $limit): int
    {
        $purged = 0;
        $begun = $this->pdo->query(sprintf(
            "SELECT o.repository_id, o.object_type, o.object_id, r.account_id
               FROM objects o JOIN repositories r ON r.repository_id = o.repository_id
              WHERE o.state = 'purging' LIMIT %d",
            $limit,
        ))->fetchAll();
        foreach ($begun as $row) {
            $purged += $this->finishPurge($row);
        }

        // Purging a manifest makes orphans of its chunk lists, and those of
        // their chunks: three passes take a whole abandoned file in one run.
        $candidates = $this->pdo->prepare(
            "SELECT o.repository_id, o.object_type, o.object_id, r.account_id
               FROM objects o JOIN repositories r ON r.repository_id = o.repository_id
              WHERE o.state IN ('stored', 'missing') AND o.stored_at < ? AND " . self::UNREFERENCED . ' LIMIT ?'
        );
        $budget = $limit - count($begun);
        for ($pass = 0; $pass < 3 && $budget > 0; $pass++) {
            $candidates->execute([$this->graceLimit()->format(Database::TIME_FORMAT), $budget]);
            $rows = $candidates->fetchAll();
            if ($rows === []) {
                break;
            }
            $budget -= count($rows);
            foreach ($rows as $row) {
                if ($this->markPurging($row)) {
                    $purged += $this->finishPurge($row);
                }
            }
        }
        return $purged;
    }

    private const UNREFERENCED = "
        NOT EXISTS (SELECT 1 FROM object_references e
                     WHERE e.repository_id = o.repository_id AND e.child_type = o.object_type AND e.child_id = o.object_id)
        AND NOT EXISTS (SELECT 1 FROM versions v
                         WHERE v.repository_id = o.repository_id AND o.object_type = 2 AND v.manifest_id = o.object_id)
        AND NOT EXISTS (SELECT 1 FROM upload_objects u
                         WHERE u.repository_id = o.repository_id AND u.object_type = o.object_type AND u.object_id = o.object_id)";

    /**
     * Decides under the locks every upload transaction begins with, where
     * no plan, publication or commit can run at the same time.
     *
     * @param array<string, mixed> $row
     */
    private function markPurging(array $row): bool
    {
        return $this->transaction(function () use ($row): bool {
            $this->accounts->lock((string) $row['account_id']);
            $this->usage->lock((string) $row['account_id']);
            $update = $this->pdo->prepare(
                "UPDATE objects o SET o.state = 'purging'
                  WHERE o.repository_id = ? AND o.object_type = ? AND o.object_id = ?
                    AND o.state IN ('stored', 'missing') AND o.stored_at < ? AND " . self::UNREFERENCED
            );
            $update->execute([
                $row['repository_id'], $row['object_type'], $row['object_id'],
                $this->graceLimit()->format(Database::TIME_FORMAT),
            ]);
            return $update->rowCount() === 1;
        });
    }

    /**
     * File first, then the row and its charge. All of it under the locks
     * and after a second look at the row: the list this row came from may
     * be old, and since then another run may have finished the purge and a
     * client stored the object anew.
     *
     * @param array<string, mixed> $row
     */
    private function finishPurge(array $row): int
    {
        $ref = ObjectRef::of((int) $row['object_type'], (string) $row['object_id']);
        if ($ref === null) {
            return 0;
        }
        return $this->transaction(function () use ($row, $ref): int {
            $accountId = (string) $row['account_id'];
            $this->accounts->lock($accountId);
            $this->usage->lock($accountId);
            $select = $this->pdo->prepare(
                "SELECT size FROM objects WHERE repository_id = ? AND object_type = ? AND object_id = ? AND state = 'purging' FOR UPDATE"
            );
            $select->execute([$row['repository_id'], $ref->type, $ref->id]);
            $size = $select->fetchColumn();
            if ($size === false || !$this->store->delete((string) $row['repository_id'], $ref)) {
                return 0;
            }
            $this->pdo->prepare('DELETE FROM object_references WHERE repository_id = ? AND parent_type = ? AND parent_id = ?')
                ->execute([$row['repository_id'], $ref->type, $ref->id]);
            $this->pdo->prepare('DELETE FROM objects WHERE repository_id = ? AND object_type = ? AND object_id = ?')
                ->execute([$row['repository_id'], $ref->type, $ref->id]);
            $this->usage->remove($accountId, Usage::charge((int) $size));
            return 1;
        });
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
     * its link and was never acknowledged. Left alone for the grace period,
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
     * file holds that lock from before its link until its row is committed.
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
