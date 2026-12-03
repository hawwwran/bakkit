<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use Bakkit\Server\Account\Accounts;
use PDO;

/**
 * The one way an object's bytes leave the server (ADR 0009, section 7;
 * ADR 0010, section 4). An object is first marked `purging` under the
 * locks every upload transaction begins with, and only when nothing refers
 * to it: no stored object, no version that can still be read, no open
 * upload. Then its file goes, and only after that its row and its charge.
 *
 * Two kinds of object qualify. One that no version ever referred to, after
 * the grace period (the reconciler's orphans). And one that a version
 * referred to, once a collection has marked it a release candidate: the
 * version or the parent object that needed it was removed on purpose. An
 * object of the second kind that merely lost its references is left alone.
 */
final class ObjectPurge
{
    private const UNREFERENCED = "
        NOT EXISTS (SELECT 1 FROM object_references e
                     WHERE e.repository_id = o.repository_id AND e.child_type = o.object_type AND e.child_id = o.object_id)
        AND NOT EXISTS (SELECT 1 FROM versions v
                         WHERE v.repository_id = o.repository_id AND o.object_type = 2 AND v.manifest_id = o.object_id
                           AND v.state <> 'purging')";
    private const UNPLANNED = "
        NOT EXISTS (SELECT 1 FROM upload_objects u
                     WHERE u.repository_id = o.repository_id AND u.object_type = o.object_type AND u.object_id = o.object_id)";
    private const ROW = 'o.repository_id = ? AND o.object_type = ? AND o.object_id = ?';

    public function __construct(
        private readonly PDO $pdo,
        private readonly Accounts $accounts,
        private readonly ObjectStore $store,
        private readonly Usage $usage,
    ) {
    }

    /**
     * Rows of objects no version ever referred to and nothing refers to now.
     *
     * @return list<array<string, mixed>> repository_id, object_type, object_id, account_id
     */
    public function orphans(string $storedBefore, int $limit): array
    {
        $select = $this->pdo->prepare(
            "SELECT o.repository_id, o.object_type, o.object_id, r.account_id
               FROM objects o JOIN repositories r ON r.repository_id = o.repository_id
              WHERE o.state IN ('stored', 'missing') AND o.committed = 0 AND o.stored_at < ?
                AND " . self::UNREFERENCED . ' AND ' . self::UNPLANNED . ' LIMIT ?'
        );
        $select->execute([$storedBefore, $limit]);
        return $select->fetchAll();
    }

    /** @return list<array<string, mixed>> rows whose purge has begun and not ended */
    public function begun(int $limit): array
    {
        return $this->rows("o.state = 'purging'", [], $limit);
    }

    /** @return list<array<string, mixed>> rows a collection has marked as possibly free */
    public function releaseCandidates(int $limit): array
    {
        return $this->rows("o.release_candidate = 1 AND o.state IN ('stored', 'missing')", [], $limit);
    }

    /**
     * Rows of a repository that is removed as a whole: manifests before
     * chunk lists before chunks, so that at no moment a stored object
     * refers to one that is gone.
     *
     * @return list<array<string, mixed>>
     */
    public function ofRepository(string $repositoryId, int $limit): array
    {
        $rows = [];
        foreach ([ObjectRef::MANIFEST, ObjectRef::CHUNK_LIST, ObjectRef::CHUNK] as $type) {
            if (count($rows) < $limit) {
                array_push($rows, ...$this->rows('o.repository_id = ? AND o.object_type = ?', [$repositoryId, $type], $limit - count($rows)));
            }
        }
        return $rows;
    }

    /**
     * Marks the manifests of versions that are being collected. For a
     * caller that holds the account's row lock.
     *
     * @param list<string> $manifestIds
     */
    public function releaseManifests(string $repositoryId, array $manifestIds): void
    {
        $mark = $this->pdo->prepare(
            'UPDATE objects SET release_candidate = 1 WHERE repository_id = ? AND object_type = ? AND object_id = ?'
        );
        foreach ($manifestIds as $manifestId) {
            $mark->execute([$repositoryId, ObjectRef::MANIFEST, $manifestId]);
        }
    }

    /** @param array<string, mixed> $row */
    public function beginOrphan(array $row, string $storedBefore): bool
    {
        return $this->locked((string) $row['account_id'], function () use ($row, $storedBefore): bool {
            $update = $this->pdo->prepare(
                "UPDATE objects o SET o.state = 'purging'
                  WHERE " . self::ROW . " AND o.state IN ('stored', 'missing') AND o.committed = 0 AND o.stored_at < ?
                    AND " . self::UNREFERENCED . ' AND ' . self::UNPLANNED
            );
            $update->execute([$row['repository_id'], $row['object_type'], $row['object_id'], $storedBefore]);
            return $update->rowCount() === 1;
        });
    }

    /**
     * Decides about a release candidate: purge it, keep it because
     * something that stays refers to it, or look again later because only
     * an open upload stands in the way.
     *
     * @param array<string, mixed> $row
     * @return bool whether the purge has begun
     */
    public function beginRelease(array $row): bool
    {
        return $this->locked((string) $row['account_id'], function () use ($row): bool {
            $key = [$row['repository_id'], $row['object_type'], $row['object_id']];
            $purge = $this->pdo->prepare(
                "UPDATE objects o SET o.state = 'purging'
                  WHERE " . self::ROW . " AND o.state IN ('stored', 'missing') AND o.release_candidate = 1
                    AND " . self::UNREFERENCED . ' AND ' . self::UNPLANNED
            );
            $purge->execute($key);
            if ($purge->rowCount() === 1) {
                return true;
            }
            // Referred to after all. Whatever removes that reference later marks the object again.
            $this->pdo->prepare(
                'UPDATE objects o SET o.release_candidate = 0 WHERE ' . self::ROW . ' AND o.release_candidate = 1 AND NOT (' . self::UNREFERENCED . ')'
            )->execute($key);
            return false;
        });
    }

    /**
     * File first, then the row and its charge. All of it under the locks
     * and after a second look at the row: the list this row came from may
     * be old, and since then another run may have finished the purge and a
     * client stored the object anew.
     *
     * @param array<string, mixed> $row
     * @return int 1 when the object is gone, 0 when it was left
     */
    public function finish(array $row): int
    {
        $ref = ObjectRef::of((int) $row['object_type'], (string) $row['object_id']);
        if ($ref === null) {
            return 0;
        }
        return $this->locked((string) $row['account_id'], function () use ($row, $ref): int {
            $key = [$row['repository_id'], $ref->type, $ref->id];
            $select = $this->pdo->prepare("SELECT size FROM objects o WHERE " . self::ROW . " AND o.state = 'purging' FOR UPDATE");
            $select->execute($key);
            $size = $select->fetchColumn();
            if ($size === false || !$this->store->delete((string) $row['repository_id'], $ref)) {
                return 0;
            }
            $this->forget((string) $row['account_id'], $key, (int) $size);
            return 1;
        });
    }

    /**
     * Removes an object of a repository that is being purged as a whole,
     * whatever refers to it.
     *
     * @param array<string, mixed> $row
     */
    public function remove(array $row): int
    {
        $ref = ObjectRef::of((int) $row['object_type'], (string) $row['object_id']);
        if ($ref === null) {
            return 0;
        }
        return $this->locked((string) $row['account_id'], function () use ($row, $ref): int {
            $key = [$row['repository_id'], $ref->type, $ref->id];
            $select = $this->pdo->prepare('SELECT size FROM objects o WHERE ' . self::ROW . ' FOR UPDATE');
            $select->execute($key);
            $size = $select->fetchColumn();
            if ($size === false || !$this->store->delete((string) $row['repository_id'], $ref)) {
                return 0;
            }
            $this->forget((string) $row['account_id'], $key, (int) $size);
            return 1;
        });
    }

    /**
     * @param list<mixed> $arguments
     * @return list<array<string, mixed>>
     */
    private function rows(string $where, array $arguments, int $limit): array
    {
        $select = $this->pdo->prepare(sprintf(
            'SELECT o.repository_id, o.object_type, o.object_id, r.account_id
               FROM objects o JOIN repositories r ON r.repository_id = o.repository_id
              WHERE %s LIMIT %d',
            $where,
            $limit,
        ));
        $select->execute($arguments);
        return $select->fetchAll();
    }

    /** @param array{mixed, mixed, mixed} $key repository, type and ID of an object whose file is gone */
    private function forget(string $accountId, array $key, int $size): void
    {
        // What this object referred to may be free now. The edge goes with
        // its parent, so this is the moment that is recorded.
        $this->pdo->prepare(
            'UPDATE objects c JOIN object_references e
                 ON e.repository_id = c.repository_id AND e.child_type = c.object_type AND e.child_id = c.object_id
                SET c.release_candidate = 1
              WHERE e.repository_id = ? AND e.parent_type = ? AND e.parent_id = ? AND c.committed = 1'
        )->execute($key);
        $this->pdo->prepare('DELETE FROM object_references WHERE repository_id = ? AND parent_type = ? AND parent_id = ?')->execute($key);
        $this->pdo->prepare('DELETE FROM objects WHERE repository_id = ? AND object_type = ? AND object_id = ?')->execute($key);
        $this->usage->remove($accountId, Usage::charge($size));
    }

    /**
     * @template T
     * @param \Closure(): T $work
     * @return T
     */
    private function locked(string $accountId, \Closure $work): mixed
    {
        $this->pdo->beginTransaction();
        try {
            $this->accounts->lock($accountId);
            $this->usage->lock($accountId);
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
