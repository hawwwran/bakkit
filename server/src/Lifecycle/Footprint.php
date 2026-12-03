<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Storage\Usage;
use PDO;

/**
 * What an account's stored bytes are kept for (ADR 0010, section 11).
 * Versions share objects, so every object is counted once, under the
 * strongest reason any version that reaches it gives: retained before
 * held before pending. What no readable version reaches is `other`:
 * objects of an upload in progress, objects on their way out, and a
 * repository in quarantine. The four add up to the stored bytes that are
 * charged against the quota.
 */
final class Footprint
{
    private const RANK = "CASE v.state WHEN 'retained' THEN 1 WHEN 'held' THEN 2 ELSE 3 END";

    public function __construct(private readonly PDO $pdo, private readonly Usage $usage)
    {
    }

    /** @return array{retained_bytes: int, held_bytes: int, pending_bytes: int, other_bytes: int} */
    public function of(string $accountId, string $repositoryId): array
    {
        // A manifest refers to chunks and chunk lists, a chunk list to
        // chunks: the manifest, one step down and two steps down is all
        // a version reaches.
        $reached = sprintf(
            "SELECT 2 AS object_type, v.manifest_id AS object_id, %1\$s AS strength
               FROM versions v WHERE v.repository_id = :r1 AND v.kind = 1 AND v.state <> 'purging'
             UNION ALL
             SELECT e.child_type, e.child_id, %1\$s
               FROM versions v JOIN object_references e
                 ON e.repository_id = v.repository_id AND e.parent_type = 2 AND e.parent_id = v.manifest_id
              WHERE v.repository_id = :r2 AND v.kind = 1 AND v.state <> 'purging'
             UNION ALL
             SELECT lower.child_type, lower.child_id, %1\$s
               FROM versions v
               JOIN object_references upper
                 ON upper.repository_id = v.repository_id AND upper.parent_type = 2 AND upper.parent_id = v.manifest_id
               JOIN object_references lower
                 ON lower.repository_id = upper.repository_id AND lower.parent_type = upper.child_type AND lower.parent_id = upper.child_id
              WHERE v.repository_id = :r3 AND v.kind = 1 AND v.state <> 'purging'",
            self::RANK,
        );
        $select = $this->pdo->prepare(
            "SELECT strongest, SUM(size) AS bytes, COUNT(*) AS objects FROM (
                 SELECT o.size, MIN(reached.strength) AS strongest
                   FROM ($reached) reached
                   JOIN objects o ON o.repository_id = :r4 AND o.object_type = reached.object_type AND o.object_id = reached.object_id
                  GROUP BY o.object_type, o.object_id, o.size
             ) counted GROUP BY strongest"
        );
        $select->execute(['r1' => $repositoryId, 'r2' => $repositoryId, 'r3' => $repositoryId, 'r4' => $repositoryId]);
        $bytes = [1 => 0, 2 => 0, 3 => 0];
        foreach ($select->fetchAll() as $row) {
            $bytes[(int) $row['strongest']] = (int) $row['bytes'] + (int) $row['objects'] * Usage::OBJECT_OVERHEAD_BYTES;
        }
        return [
            'retained_bytes' => $bytes[1],
            'held_bytes' => $bytes[2],
            'pending_bytes' => $bytes[3],
            'other_bytes' => max(0, $this->usage->of($accountId)['stored'] - array_sum($bytes)),
        ];
    }
}
