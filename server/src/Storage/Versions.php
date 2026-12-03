<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use PDO;

/** The catalog of a repository: its committed versions in commit order (ADR 0009, sections 1 and 8). */
final class Versions
{
    public const MAX_PAGE = 1000;

    public function __construct(private readonly PDO $pdo)
    {
    }

    /**
     * A version whose removal has begun is not listed: its objects are going.
     *
     * @return list<array<string, mixed>> rows with `commit_seq` above `$after`, ascending
     */
    public function page(string $repositoryId, int $after, int $limit): array
    {
        $select = $this->pdo->prepare(sprintf(
            "SELECT commit_seq, version_id, file_id, root_id, kind, manifest_id, reference_digest, key_id, received_at,
                    state, reason, eligible_at, deletion_generation
               FROM versions WHERE repository_id = ? AND commit_seq > ? AND state <> 'purging' ORDER BY commit_seq LIMIT %d",
            max(1, min($limit, self::MAX_PAGE)),
        ));
        $select->execute([$repositoryId, $after]);
        return $select->fetchAll();
    }

    /** The ciphertext length of an object the repository has on record, null when it has none. */
    public function objectSize(string $repositoryId, ObjectRef $ref): ?int
    {
        $select = $this->pdo->prepare(
            "SELECT size FROM objects WHERE repository_id = ? AND object_type = ? AND object_id = ? AND state <> 'purging'"
        );
        $select->execute([$repositoryId, $ref->type, $ref->id]);
        $size = $select->fetchColumn();
        return $size === false ? null : (int) $size;
    }
}
