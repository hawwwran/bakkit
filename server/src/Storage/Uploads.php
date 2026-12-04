<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use Bakkit\Server\Account\Accounts;
use Bakkit\Server\Account\Keys;
use Bakkit\Server\Account\Repositories;
use Bakkit\Server\Account\Session;
use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use PDO;

/**
 * The upload lifecycle of ADR 0009, section 3: plan with reservation, one
 * object at a time across the filesystem boundary, a commit that is SQL
 * only, abort.
 *
 * Every transaction here, and every one of the reconciler, begins by locking
 * the account's row and then the usage rows. Plans, publications, commits
 * and purges therefore happen one after the other, on the whole server, and
 * their locks on the object tables cannot form a cycle.
 */
final class Uploads
{
    public const LIFETIME_SECONDS = 86400;
    public const MAX_OBJECT_BYTES = 4 * 1024 * 1024 + 1024;
    public const MAX_OBJECTS_PER_PLAN = 256;
    public const MAX_REFERENCES_PER_OBJECT = 4096;
    public const MAX_REFERENCES_PER_PLAN = 8192;
    public const MAX_OBJECTS_PER_UPLOAD = 100000;
    public const MAX_VERSIONS_PER_COMMIT = 256;

    private const LOOKUP_BATCH = 500;

    /**
     * @param array<string, int> $quotaBytes by account handle
     * @param ?\Closure(string): void $step called with the name of each step
     *        of a publication or commit; tests stop there to stand in for a crash
     */
    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly string $serverId,
        private readonly array $quotaBytes,
        private readonly int $globalLimitBytes,
        private readonly int $operationalReserveBytes,
        private readonly Accounts $accounts,
        private readonly Repositories $repositories,
        private readonly Keys $keys,
        private readonly ObjectStore $store,
        private readonly Usage $usage,
        private readonly ?\Closure $step = null,
    ) {
    }

    /**
     * @param list<PlannedObject> $objects
     * @return list<array{ref: ObjectRef, state: string}> `stored` or `upload` per object, in the given order
     * @throws ApiError
     */
    public function plan(Session $session, string $uploadId, array $objects): array
    {
        return $this->transaction(function () use ($session, $uploadId, $objects): array {
            $repositoryId = $this->lockAccount($session);
            $usage = $this->usage->lock($session->account->accountId);
            $upload = $this->openUpload($session, $repositoryId, $uploadId, create: true);
            if ($upload['object_count'] + count($objects) > self::MAX_OBJECTS_PER_UPLOAD) {
                throw new ApiError(409, 'UPLOAD_TOO_LARGE');
            }

            $planned = $this->plannedRows($uploadId, array_map(static fn (PlannedObject $o): ObjectRef => $o->ref, $objects));
            $children = array_merge([], ...array_map(static fn (PlannedObject $o): array => $o->children, $objects));
            $known = $this->knownDigests($repositoryId, $uploadId, $children);
            $stored = $this->storedRows($repositoryId, array_map(static fn (PlannedObject $o): ObjectRef => $o->ref, $objects));

            $answers = [];
            $insert = $this->pdo->prepare(
                'INSERT INTO upload_objects
                    (upload_id, object_type, object_id, repository_id, size, sha256, reference_digest, children, state)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)'
            );
            $needed = 0;
            $added = 0;
            foreach ($objects as $object) {
                $key = $object->ref->packed();
                $digest = $this->digest($object, $known);
                $row = $planned[$key] ?? null;
                if ($row !== null) {
                    if ($row['size'] !== $object->size || $row['sha256'] !== $object->sha256 || $row['reference_digest'] !== $digest) {
                        throw new ApiError(409, 'PLAN_MISMATCH');
                    }
                    $answers[] = ['ref' => $object->ref, 'state' => $row['state'] === 'stored' ? 'stored' : 'upload'];
                    $known[$key] = $digest;
                    continue;
                }
                $existing = $stored[$key] ?? null;
                if ($existing !== null && $existing['state'] === 'purging') {
                    // Its file is on the way out; the ID is free again once it is gone.
                    throw new ApiError(409, 'OBJECT_BUSY', ['Retry-After' => '60']);
                }
                if ($existing !== null && $existing['reference_digest'] !== $digest) {
                    // The repository has this object and it refers to other
                    // objects than declared here. Its edges stay as they are,
                    // and no digest that disagrees with them is recorded.
                    throw new ApiError(409, 'PLAN_MISMATCH');
                }
                $isStored = $existing !== null && $existing['state'] === 'stored';
                if (!$isStored) {
                    $needed += Usage::charge($object->size);
                }
                $insert->execute([
                    $uploadId, $object->ref->type, $object->ref->id, $repositoryId, $object->size, $object->sha256, $digest,
                    implode('', array_map(static fn (ObjectRef $child): string => $child->packed(), $object->children)),
                    $isStored ? 'stored' : 'planned',
                ]);
                $planned[$key] = ['size' => $object->size, 'sha256' => $object->sha256, 'reference_digest' => $digest, 'state' => $isStored ? 'stored' : 'planned'];
                $known[$key] = $digest;
                $added++;
                $answers[] = ['ref' => $object->ref, 'state' => $isStored ? 'stored' : 'upload'];
            }

            if ($needed > 0) {
                $this->admit($session, $usage, $needed);
                $this->usage->reserve($session->account->accountId, $needed);
            }
            $this->pdo->prepare(
                'UPDATE uploads SET reserved_bytes = reserved_bytes + ?, object_count = object_count + ?, expires_at = ? WHERE upload_id = ?'
            )->execute([$needed, $added, $this->clock->now()->getTimestamp() + self::LIFETIME_SECONDS, $uploadId]);
            return $answers;
        });
    }

    /**
     * Takes the ciphertext of one planned object and publishes it.
     *
     * @param resource $body
     * @return string `stored`
     * @throws ApiError
     */
    public function store(Session $session, string $uploadId, ObjectRef $ref, ?int $contentLength, $body): string
    {
        $repositoryId = (string) $session->account->repositoryId;
        if ($this->findUpload($session, $repositoryId, $uploadId, forUpdate: false)['state'] !== 'open') {
            throw new ApiError(409, 'UPLOAD_CLOSED');
        }
        $planned = $this->plannedRows($uploadId, [$ref])[$ref->packed()] ?? null;
        if ($planned === null) {
            throw new ApiError(404, 'OBJECT_NOT_PLANNED');
        }
        if ($planned['state'] === 'stored') {
            return 'stored';
        }
        // Refused before a byte is read: the reservation covers the planned length only.
        if ($contentLength !== $planned['size']) {
            throw new ApiError(400, 'LENGTH_MISMATCH');
        }

        $written = $this->store->stage($uploadId, $ref, $body, $planned['size']);
        if ($written === null) {
            throw new ApiError(507, 'STORAGE_UNAVAILABLE');
        }
        if ($written['length'] !== $planned['size']) {
            $this->store->discardStaged($written['path']);
            throw new ApiError(400, 'LENGTH_MISMATCH');
        }
        if ($written['sha256'] !== $planned['sha256']) {
            $this->store->discardStaged($written['path']);
            throw new ApiError(422, 'HASH_MISMATCH');
        }
        $this->step('staged');

        try {
            $this->transaction(fn () => $this->publish($session, $uploadId, $ref, $written['path']));
        } catch (ApiError | \PDOException $failure) {
            $this->store->discardStaged($written['path']);
            throw $failure;
        }
        $this->step('published');
        $this->store->discardStaged($written['path']);
        return 'stored';
    }

    /**
     * @param list<VersionRequest> $versions
     * @return array{first_commit_seq: int, version_count: int}
     * @throws ApiError
     */
    public function commit(Session $session, string $uploadId, array $versions, string $signature): array
    {
        return $this->transaction(function () use ($session, $uploadId, $versions, $signature): array {
            $repositoryId = $this->lockAccount($session);
            $message = SignedMessage::commit(
                $this->serverId,
                $session->account->accountId,
                $repositoryId,
                $session->account->epoch,
                $session->keyId,
                $uploadId,
                $versions,
            );
            $request = hash('sha256', $message, true);
            // Deletions alone bring no object, so no plan has created their
            // upload. A commit that is refused below rolls this back.
            $upload = $this->findUpload($session, $repositoryId, $uploadId, forUpdate: true, create: true);
            if ($upload['state'] === 'committed' && $upload['commit_request'] === $request) {
                return ['first_commit_seq' => (int) $upload['first_commit_seq'], 'version_count' => (int) $upload['version_count']];
            }
            if ($upload['state'] !== 'open') {
                throw new ApiError(409, 'UPLOAD_CLOSED');
            }
            $key = $this->keys->find($repositoryId, $session->keyId);
            if ($key === null || !SignedMessage::verify($signature, $message, $key->publicKey)) {
                throw ApiError::authenticationFailed();
            }

            $this->checkVersions($repositoryId, $versions);
            $first = $this->repositories->takeCommitNumbers($repositoryId, count($versions));
            $insert = $this->pdo->prepare(
                'INSERT INTO versions
                    (repository_id, commit_seq, version_id, file_id, root_id, kind, manifest_id, reference_digest,
                     upload_id, key_id, received_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)'
            );
            $now = $this->clock->now()->format(Database::TIME_FORMAT);
            foreach ($versions as $index => $version) {
                $content = $version->kind === VersionRequest::KIND_CONTENT;
                $insert->execute([
                    $repositoryId, $first + $index, $version->versionId, $version->fileId, $version->rootId, $version->kind,
                    $content ? $version->manifestId : null, $content ? $version->referenceDigest : null,
                    $uploadId, $session->keyId, $now,
                ]);
            }

            $this->markCommitted($repositoryId, array_values(array_filter(array_map(
                static fn (VersionRequest $v): ?string => $v->kind === VersionRequest::KIND_CONTENT ? $v->manifestId : null,
                $versions,
            ))));
            $this->step('versions-inserted');
            $this->close($session->account->accountId, $upload, 'committed');
            $this->pdo->prepare(
                'UPDATE uploads SET commit_request = ?, signature = ?, first_commit_seq = ?, version_count = ? WHERE upload_id = ?'
            )->execute([$request, $signature, $first, count($versions), $uploadId]);
            $this->step('before-commit');
            return ['first_commit_seq' => $first, 'version_count' => count($versions)];
        });
    }

    /** @throws ApiError */
    public function abort(Session $session, string $uploadId): void
    {
        $this->transaction(function () use ($session, $uploadId): void {
            $repositoryId = $this->lockAccount($session);
            $upload = $this->findUpload($session, $repositoryId, $uploadId, forUpdate: true);
            if ($upload['state'] === 'committed') {
                throw new ApiError(409, 'UPLOAD_CLOSED');
            }
            if ($upload['state'] === 'open') {
                $this->close($session->account->accountId, $upload, 'aborted');
            }
        });
    }

    /**
     * Closes every open upload of the account, for a caller that holds the
     * account's row lock: an account whose closure is scheduled takes no
     * further data, and what was reserved for it is free at once.
     */
    public function abortAll(string $accountId): void
    {
        $this->usage->lock($accountId);
        $open = $this->pdo->prepare("SELECT * FROM uploads WHERE account_id = ? AND state = 'open' FOR UPDATE");
        $open->execute([$accountId]);
        foreach ($open->fetchAll() as $upload) {
            $this->close($accountId, $upload, 'aborted');
        }
    }

    /**
     * Removes every trace of the uploads of a repository that is purged as
     * a whole. For a caller that holds the account's row lock and the
     * usage locks.
     */
    public function forgetRepository(string $accountId, string $repositoryId): void
    {
        $open = $this->pdo->prepare("SELECT * FROM uploads WHERE repository_id = ? AND state = 'open' FOR UPDATE");
        $open->execute([$repositoryId]);
        foreach ($open->fetchAll() as $upload) {
            $this->close($accountId, $upload, 'aborted');
        }
        $this->pdo->prepare('DELETE FROM upload_objects WHERE repository_id = ?')->execute([$repositoryId]);
        $this->pdo->prepare('DELETE FROM uploads WHERE repository_id = ?')->execute([$repositoryId]);
    }

    /**
     * Cron: closes uploads nobody touched for LIFETIME_SECONDS.
     *
     * @return int how many were closed
     */
    public function expire(int $limit): int
    {
        $due = $this->pdo->prepare(
            sprintf("SELECT upload_id, account_id FROM uploads WHERE state = 'open' AND expires_at <= ? LIMIT %d", $limit)
        );
        $due->execute([$this->clock->now()->getTimestamp()]);
        $closed = 0;
        foreach ($due->fetchAll() as $row) {
            $closed += $this->transaction(function () use ($row): int {
                if ($this->accounts->lock((string) $row['account_id']) === null) {
                    return 0;
                }
                $this->usage->lock((string) $row['account_id']);
                $select = $this->pdo->prepare('SELECT * FROM uploads WHERE upload_id = ? FOR UPDATE');
                $select->execute([$row['upload_id']]);
                $upload = $select->fetch();
                if ($upload === false || $upload['state'] !== 'open' || (int) $upload['expires_at'] > $this->clock->now()->getTimestamp()) {
                    return 0;
                }
                $this->close((string) $row['account_id'], $upload, 'aborted');
                return 1;
            });
        }
        return $closed;
    }

    /**
     * Ends an open upload inside the caller's transaction. Staging files go
     * first: the reservation that covered them is released only once they
     * are gone.
     *
     * @param array<string, mixed> $upload
     */
    private function close(string $accountId, array $upload, string $state): void
    {
        $uploadId = (string) $upload['upload_id'];
        if (!$this->store->removeStaging($uploadId)) {
            throw new \RuntimeException('staging files of an upload could not be removed');
        }
        $this->step('staging-removed');
        $this->usage->release($accountId, (int) $upload['reserved_bytes']);
        $this->pdo->prepare('DELETE FROM upload_objects WHERE upload_id = ?')->execute([$uploadId]);
        $this->pdo->prepare('UPDATE uploads SET state = ?, reserved_bytes = 0, closed_at = ? WHERE upload_id = ?')
            ->execute([$state, $this->clock->now()->format(Database::TIME_FORMAT), $uploadId]);
    }

    /** Steps 2 and 3 of ADR 0009, section 4, inside a transaction. */
    private function publish(Session $session, string $uploadId, ObjectRef $ref, string $stagedPath): void
    {
        $accountId = $session->account->accountId;
        $repositoryId = $this->lockAccount($session);
        $this->openUpload($session, $repositoryId, $uploadId, create: false);
        $planned = $this->plannedRows($uploadId, [$ref])[$ref->packed()] ?? null;
        if ($planned === null) {
            throw new ApiError(404, 'OBJECT_NOT_PLANNED');
        }
        if ($planned['state'] === 'stored') {
            return;
        }
        $reserved = Usage::charge($planned['size']);
        $existing = $this->storedStates($repositoryId, [$ref])[$ref->packed()] ?? null;
        if ($existing === 'purging') {
            throw new ApiError(409, 'OBJECT_BUSY', ['Retry-After' => '60']);
        }
        if ($existing === 'stored') {
            // The repository has this object already and keeps the one it has.
            $this->usage->release($accountId, $reserved);
        } elseif ($existing === 'missing') {
            $this->usage->store($accountId, $reserved, $this->replaceMissing($repositoryId, $ref, $stagedPath));
        } else {
            $children = ObjectRef::unpackList($planned['children']);
            $stored = $this->storedStates($repositoryId, $children);
            foreach ($children as $child) {
                if (($stored[$child->packed()] ?? null) !== 'stored') {
                    throw new ApiError(409, 'REFERENCES_MISSING');
                }
            }
            $this->step('before-rename');
            $file = ['size' => $planned['size'], 'sha256' => $planned['sha256']];
            if (!$this->store->publish($stagedPath, $repositoryId, $ref)) {
                // A file without a row: an earlier publication stopped after
                // its rename. It is a verified upload of this ID, and it stays.
                $file = $this->store->describe($repositoryId, $ref) ?? throw new \RuntimeException('published file is unreadable');
            }
            $this->step('after-rename');
            $this->pdo->prepare(
                "INSERT INTO objects (repository_id, object_type, object_id, size, sha256, reference_digest, state, stored_at)
                 VALUES (?, ?, ?, ?, ?, ?, 'stored', ?)"
            )->execute([
                $repositoryId, $ref->type, $ref->id, $file['size'], $file['sha256'], $planned['reference_digest'],
                $this->clock->now()->format(Database::TIME_FORMAT),
            ]);
            $edge = $this->pdo->prepare(
                'INSERT IGNORE INTO object_references (repository_id, parent_type, parent_id, child_type, child_id)
                 VALUES (?, ?, ?, ?, ?)'
            );
            foreach ($children as $child) {
                $edge->execute([$repositoryId, $ref->type, $ref->id, $child->type, $child->id]);
            }
            $this->usage->store($accountId, $reserved, Usage::charge($file['size']));
        }
        $this->pdo->prepare('UPDATE uploads SET reserved_bytes = reserved_bytes - ?, expires_at = ? WHERE upload_id = ?')
            ->execute([$reserved, $this->clock->now()->getTimestamp() + self::LIFETIME_SECONDS, $uploadId]);
        $this->pdo->prepare("UPDATE upload_objects SET state = 'stored' WHERE upload_id = ? AND object_type = ? AND object_id = ?")
            ->execute([$uploadId, $ref->type, $ref->id]);
        $this->step('before-publish-commit');
    }

    /**
     * The row says the file was lost: the upload takes its place. The row
     * keeps its references and digest and gets the new file's length and
     * hash.
     *
     * @return int how much the stored charge grows, which may be negative
     */
    private function replaceMissing(string $repositoryId, ObjectRef $ref, string $stagedPath): int
    {
        $select = $this->pdo->prepare('SELECT size, sha256 FROM objects WHERE repository_id = ? AND object_type = ? AND object_id = ?');
        $select->execute([$repositoryId, $ref->type, $ref->id]);
        $row = $select->fetch();
        $before = (int) $row['size'];
        if (!$this->store->publish($stagedPath, $repositoryId, $ref)) {
            // A file is in the way. If it is the object this row describes,
            // it came back and stays. Anything else, a truncated file for
            // one, is what made the object missing and gives way to the
            // verified upload.
            $there = $this->store->describe($repositoryId, $ref);
            if ($there === null || $there['size'] !== $before || $there['sha256'] !== $row['sha256']) {
                if (!$this->store->delete($repositoryId, $ref) || !$this->store->publish($stagedPath, $repositoryId, $ref)) {
                    throw new \RuntimeException('cannot replace a damaged object file');
                }
            }
        }
        $file = $this->store->describe($repositoryId, $ref) ?? throw new \RuntimeException('published file is unreadable');
        $this->pdo->prepare(
            "UPDATE objects SET state = 'stored', size = ?, sha256 = ? WHERE repository_id = ? AND object_type = ? AND object_id = ?"
        )->execute([$file['size'], $file['sha256'], $repositoryId, $ref->type, $ref->id]);
        return $file['size'] - $before;
    }

    /**
     * @param array{account: array{stored: int, reserved: int}, server: array{stored: int, reserved: int}} $usage
     * @throws ApiError QUOTA_EXCEEDED or STORAGE_UNAVAILABLE
     */
    private function admit(Session $session, array $usage, int $needed): void
    {
        $quota = $this->quotaBytes[$session->account->handle] ?? 0;
        $available = max(0, min(
            $quota - $usage['account']['stored'] - $usage['account']['reserved'],
            $this->globalLimitBytes - $usage['server']['stored'] - $usage['server']['reserved'],
        ));
        if ($needed > $available) {
            throw new ApiError(409, 'QUOTA_EXCEEDED', [], ['required_bytes' => $needed, 'available_bytes' => $available]);
        }
        // Other applications on the hosting fill the same disk; what is
        // already reserved has to fit as well as the new batch.
        if ($this->store->freeBytes() - $usage['server']['reserved'] - $needed < $this->operationalReserveBytes) {
            throw new ApiError(507, 'STORAGE_UNAVAILABLE');
        }
    }

    /**
     * Records that versions refer to these manifests and to everything the
     * manifests reach: from now on these objects are removed only by a
     * collection that names them (ADR 0010, section 4). A manifest refers
     * to chunks and chunk lists, a chunk list to chunks, so two steps down
     * reach everything.
     *
     * @param list<string> $manifestIds
     */
    private function markCommitted(string $repositoryId, array $manifestIds): void
    {
        $manifest = $this->pdo->prepare(
            'UPDATE objects SET committed = 1 WHERE repository_id = ? AND object_type = ? AND object_id = ? AND committed = 0'
        );
        $children = $this->pdo->prepare(
            'UPDATE objects c JOIN object_references e
                 ON e.repository_id = c.repository_id AND e.child_type = c.object_type AND e.child_id = c.object_id
                SET c.committed = 1
              WHERE e.repository_id = ? AND e.parent_type = ? AND e.parent_id = ? AND c.committed = 0'
        );
        $grandchildren = $this->pdo->prepare(
            'UPDATE objects c
               JOIN object_references lower
                 ON lower.repository_id = c.repository_id AND lower.child_type = c.object_type AND lower.child_id = c.object_id
               JOIN object_references upper
                 ON upper.repository_id = lower.repository_id AND upper.child_type = lower.parent_type AND upper.child_id = lower.parent_id
                SET c.committed = 1
              WHERE upper.repository_id = ? AND upper.parent_type = ? AND upper.parent_id = ? AND c.committed = 0'
        );
        foreach ($manifestIds as $manifestId) {
            $manifest->execute([$repositoryId, ObjectRef::MANIFEST, $manifestId]);
            // A manifest committed before has had its objects marked then.
            if ($manifest->rowCount() === 1) {
                $grandchildren->execute([$repositoryId, ObjectRef::MANIFEST, $manifestId]);
                $children->execute([$repositoryId, ObjectRef::MANIFEST, $manifestId]);
            }
        }
    }

    /**
     * @param list<VersionRequest> $versions
     * @throws ApiError
     */
    private function checkVersions(string $repositoryId, array $versions): void
    {
        $ids = array_map(static fn (VersionRequest $v): string => $v->versionId, $versions);
        if (count(array_unique($ids)) !== count($ids)) {
            throw ApiError::invalidRequest();
        }
        $taken = $this->pdo->prepare('SELECT 1 FROM versions WHERE repository_id = ? AND version_id = ?');
        $manifest = $this->pdo->prepare(
            'SELECT state, reference_digest FROM objects WHERE repository_id = ? AND object_type = ? AND object_id = ? FOR UPDATE'
        );
        foreach ($versions as $version) {
            $taken->execute([$repositoryId, $version->versionId]);
            if ($taken->fetchColumn() !== false) {
                throw new ApiError(409, 'VERSION_EXISTS');
            }
            if ($version->kind !== VersionRequest::KIND_CONTENT) {
                if ($version->manifestId !== str_repeat("\0", 16) || $version->referenceDigest !== str_repeat("\0", 32)) {
                    throw ApiError::invalidRequest();
                }
                continue;
            }
            if ($version->versionId !== $version->manifestId) {
                throw ApiError::invalidRequest();
            }
            $manifest->execute([$repositoryId, ObjectRef::MANIFEST, $version->manifestId]);
            $row = $manifest->fetch();
            if ($row === false || $row['state'] !== 'stored') {
                throw new ApiError(409, 'MANIFEST_NOT_STORED');
            }
            if ($row['reference_digest'] !== $version->referenceDigest) {
                throw new ApiError(409, 'REFERENCE_MISMATCH');
            }
        }
    }

    /**
     * D(object) from the declared children. Each child must be known: stored
     * in the repository, planned in this upload, or earlier in this request.
     *
     * @param array<string, string> $known digests by packed reference
     * @throws ApiError
     */
    private function digest(PlannedObject $object, array $known): string
    {
        $children = [];
        foreach ($object->children as $child) {
            $digest = $known[$child->packed()] ?? null;
            if ($digest === null) {
                throw new ApiError(409, 'REFERENCE_UNKNOWN');
            }
            $children[] = [$child, $digest];
        }
        return ReferenceDigest::of($object->ref, $children);
    }

    /**
     * @param list<ObjectRef> $refs
     * @return array<string, string> digest by packed reference, for those stored in the repository or planned in the upload
     */
    private function knownDigests(string $repositoryId, string $uploadId, array $refs): array
    {
        $known = [];
        foreach ($this->batches($refs) as [$tuples, $values]) {
            $objects = $this->pdo->prepare(
                "SELECT object_type, object_id, reference_digest FROM objects
                  WHERE repository_id = ? AND state = 'stored' AND (object_type, object_id) IN ($tuples)"
            );
            $objects->execute([$repositoryId, ...$values]);
            $planned = $this->pdo->prepare(
                "SELECT object_type, object_id, reference_digest FROM upload_objects
                  WHERE upload_id = ? AND (object_type, object_id) IN ($tuples)"
            );
            $planned->execute([$uploadId, ...$values]);
            foreach ([...$objects->fetchAll(), ...$planned->fetchAll()] as $row) {
                $known[chr((int) $row['object_type']) . $row['object_id']] = (string) $row['reference_digest'];
            }
        }
        return $known;
    }

    /**
     * @param list<ObjectRef> $refs
     * @return array<string, string> state by packed reference, for those that have a row
     */
    private function storedStates(string $repositoryId, array $refs): array
    {
        return array_map(static fn (array $row): string => $row['state'], $this->storedRows($repositoryId, $refs));
    }

    /**
     * @param list<ObjectRef> $refs
     * @return array<string, array{state: string, reference_digest: string}> by packed reference, for those that have a row
     */
    private function storedRows(string $repositoryId, array $refs): array
    {
        $found = [];
        foreach ($this->batches($refs) as [$tuples, $values]) {
            $select = $this->pdo->prepare(
                "SELECT object_type, object_id, state, reference_digest FROM objects
                  WHERE repository_id = ? AND (object_type, object_id) IN ($tuples) FOR UPDATE"
            );
            $select->execute([$repositoryId, ...$values]);
            foreach ($select->fetchAll() as $row) {
                $found[chr((int) $row['object_type']) . $row['object_id']] = [
                    'state' => (string) $row['state'],
                    'reference_digest' => (string) $row['reference_digest'],
                ];
            }
        }
        return $found;
    }

    /**
     * @param list<ObjectRef> $refs
     * @return array<string, array{size: int, sha256: string, reference_digest: string, children: string, state: string}>
     */
    private function plannedRows(string $uploadId, array $refs): array
    {
        $rows = [];
        foreach ($this->batches($refs) as [$tuples, $values]) {
            $select = $this->pdo->prepare(
                "SELECT object_type, object_id, size, sha256, reference_digest, children, state FROM upload_objects
                  WHERE upload_id = ? AND (object_type, object_id) IN ($tuples)"
            );
            $select->execute([$uploadId, ...$values]);
            foreach ($select->fetchAll() as $row) {
                $rows[chr((int) $row['object_type']) . $row['object_id']] = [
                    'size' => (int) $row['size'],
                    'sha256' => (string) $row['sha256'],
                    'reference_digest' => (string) $row['reference_digest'],
                    'children' => (string) $row['children'],
                    'state' => (string) $row['state'],
                ];
            }
        }
        return $rows;
    }

    /**
     * Distinct references in groups small enough for one statement.
     *
     * @param list<ObjectRef> $refs
     * @return list<array{string, list<int|string>}> placeholders and their values
     */
    private function batches(array $refs): array
    {
        $distinct = [];
        foreach ($refs as $ref) {
            $distinct[$ref->packed()] = $ref;
        }
        $batches = [];
        foreach (array_chunk(array_values($distinct), self::LOOKUP_BATCH) as $chunk) {
            $values = [];
            foreach ($chunk as $ref) {
                $values[] = $ref->type;
                $values[] = $ref->id;
            }
            $batches[] = [implode(', ', array_fill(0, count($chunk), '(?, ?)')), $values];
        }
        return $batches;
    }

    /**
     * Locks the account and the usage rows and returns the account's
     * repository. A session that was valid a moment ago may have lost its
     * repository or its right to back up to a concurrent closure or reset.
     *
     * @throws ApiError
     */
    private function lockAccount(Session $session): string
    {
        $account = $this->accounts->lock($session->account->accountId);
        if (
            $account === null
            || $account->repositoryId === null
            || $account->repositoryId !== $session->account->repositoryId
            || $account->epoch !== $session->account->epoch
            || $account->state !== $session->account->state
        ) {
            throw ApiError::authenticationFailed();
        }
        $this->usage->lock($account->accountId);
        return $account->repositoryId;
    }

    /**
     * The upload when it is open and belongs to the session's device.
     *
     * @return array<string, mixed>
     * @throws ApiError
     */
    private function openUpload(Session $session, string $repositoryId, string $uploadId, bool $create): array
    {
        $upload = $this->findUpload($session, $repositoryId, $uploadId, forUpdate: true, create: $create);
        if ($upload['state'] !== 'open') {
            throw new ApiError(409, 'UPLOAD_CLOSED');
        }
        return $upload;
    }

    /**
     * The upload in any state, when it belongs to the session's device. With
     * `$create` an upload nobody has heard of yet begins here, open and empty.
     *
     * @return array<string, mixed>
     * @throws ApiError
     */
    private function findUpload(
        Session $session,
        string $repositoryId,
        string $uploadId,
        bool $forUpdate,
        bool $create = false,
    ): array {
        $select = $this->pdo->prepare('SELECT * FROM uploads WHERE upload_id = ?' . ($forUpdate ? ' FOR UPDATE' : ''));
        $select->execute([$uploadId]);
        $upload = $select->fetch();
        if ($upload === false && $create) {
            $now = $this->clock->now();
            $this->pdo->prepare(
                "INSERT INTO uploads
                    (upload_id, account_id, repository_id, key_id, state, reserved_bytes, object_count, created_at, expires_at)
                 VALUES (?, ?, ?, ?, 'open', 0, 0, ?, ?)"
            )->execute([
                $uploadId, $session->account->accountId, $repositoryId, $session->keyId,
                $now->format(Database::TIME_FORMAT), $now->getTimestamp() + self::LIFETIME_SECONDS,
            ]);
            $select->execute([$uploadId]);
            $upload = $select->fetch();
        }
        if ($upload === false || $upload['repository_id'] !== $repositoryId || $upload['key_id'] !== $session->keyId) {
            throw new ApiError(404, 'UPLOAD_NOT_FOUND');
        }
        return $upload;
    }

    private function step(string $name): void
    {
        if ($this->step !== null) {
            ($this->step)($name);
        }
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
