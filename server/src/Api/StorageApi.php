<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Api;

use Bakkit\Server\Account\Session;
use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Http\Input;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Response;
use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\ObjectStore;
use Bakkit\Server\Storage\PlannedObject;
use Bakkit\Server\Storage\ReferenceDigest;
use Bakkit\Server\Storage\Uploads;
use Bakkit\Server\Storage\Usage;
use Bakkit\Server\Storage\VersionRequest;
use Bakkit\Server\Storage\Versions;

/**
 * The upload and read routes (ADR 0009, section 9). Every limit on what a
 * request may contain is applied here, before the services see it.
 */
final class StorageApi
{
    /** Nesting of a plan body: objects, their references, each a small object. */
    private const PLAN_DEPTH = 6;

    /** @param array<string, int> $quotaBytes by account handle */
    public function __construct(
        private readonly array $quotaBytes,
        private readonly Uploads $uploads,
        private readonly Versions $versions,
        private readonly ObjectStore $store,
        private readonly Usage $usage,
    ) {
    }

    /** @param array<string, string> $path */
    public function plan(Session $session, Request $request, array $path): Response
    {
        $input = Input::fromRequest($request, Request::MAX_JSON_BYTES, self::PLAN_DEPTH);
        $objects = [];
        $references = 0;
        foreach ($input->objects('objects', Uploads::MAX_OBJECTS_PER_PLAN) as $entry) {
            $ref = self::ref($entry);
            $children = [];
            foreach ($entry->objects('references', Uploads::MAX_REFERENCES_PER_OBJECT) as $reference) {
                $child = self::ref($reference);
                if (!$ref->mayReferTo($child)) {
                    throw ApiError::invalidRequest();
                }
                $children[] = $child;
            }
            $references += count($children);
            $objects[] = new PlannedObject(
                $ref,
                $entry->int('size', 1, Uploads::MAX_OBJECT_BYTES),
                $entry->hex('sha256', 32),
                $children,
            );
        }
        $distinct = array_unique(array_map(static fn (PlannedObject $object): string => $object->ref->packed(), $objects));
        if ($objects === [] || count($distinct) !== count($objects) || $references > Uploads::MAX_REFERENCES_PER_PLAN) {
            throw ApiError::invalidRequest();
        }

        $answers = $this->uploads->plan($session, self::id($path, 'upload_id'), $objects);
        return new Response(200, ['objects' => array_map(
            static fn (array $answer): array => [
                'type' => $answer['ref']->type,
                'id' => $answer['ref']->hex(),
                'state' => $answer['state'],
            ],
            $answers,
        )]);
    }

    /** @param array<string, string> $path */
    public function storeObject(Session $session, Request $request, array $path): Response
    {
        $ref = self::pathRef($path);
        $body = $request->openBody();
        try {
            $state = $this->uploads->store($session, self::id($path, 'upload_id'), $ref, $request->contentLength, $body);
        } finally {
            fclose($body);
        }
        return new Response(200, ['type' => $ref->type, 'id' => $ref->hex(), 'state' => $state]);
    }

    /** @param array<string, string> $path */
    public function commit(Session $session, Request $request, array $path): Response
    {
        $input = Input::fromRequest($request, Request::MAX_JSON_BYTES);
        $versions = [];
        foreach ($input->objects('versions', Uploads::MAX_VERSIONS_PER_COMMIT) as $entry) {
            $kind = match ($entry->string('kind')) {
                'content' => VersionRequest::KIND_CONTENT,
                'tombstone' => VersionRequest::KIND_TOMBSTONE,
                default => throw ApiError::invalidRequest(),
            };
            $content = $kind === VersionRequest::KIND_CONTENT;
            $versions[] = new VersionRequest(
                $entry->hex('version_id', SignedMessage::ID_LEN),
                $entry->hex('file_id', SignedMessage::ID_LEN),
                $entry->hex('root_id', SignedMessage::ID_LEN),
                $kind,
                $content ? $entry->hex('manifest_id', SignedMessage::ID_LEN) : str_repeat("\0", SignedMessage::ID_LEN),
                $content ? $entry->hex('reference_digest', ReferenceDigest::LENGTH) : str_repeat("\0", ReferenceDigest::LENGTH),
            );
        }
        if ($versions === []) {
            throw ApiError::invalidRequest();
        }
        $outcome = $this->uploads->commit(
            $session,
            self::id($path, 'upload_id'),
            $versions,
            $input->hex('signature', SignedMessage::SIGNATURE_LEN),
        );
        return new Response(200, [
            'versions' => array_map(
                static fn (VersionRequest $version, int $index): array => [
                    'version_id' => bin2hex($version->versionId),
                    'commit_seq' => $outcome['first_commit_seq'] + $index,
                ],
                $versions,
                array_keys($versions),
            ),
        ]);
    }

    /** @param array<string, string> $path */
    public function abort(Session $session, array $path): Response
    {
        $this->uploads->abort($session, self::id($path, 'upload_id'));
        return new Response(200, ['state' => 'aborted']);
    }

    public function versions(Session $session, Request $request): Response
    {
        $after = self::queryInt($request, 'after', 0, PHP_INT_MAX, 0);
        $limit = self::queryInt($request, 'limit', 1, Versions::MAX_PAGE, Versions::MAX_PAGE);
        $rows = $this->versions->page((string) $session->account->repositoryId, $after, $limit);
        return new Response(200, [
            'versions' => array_map(static fn (array $row): array => [
                'commit_seq' => (int) $row['commit_seq'],
                'version_id' => bin2hex((string) $row['version_id']),
                'file_id' => bin2hex((string) $row['file_id']),
                'root_id' => bin2hex((string) $row['root_id']),
                'kind' => (int) $row['kind'] === VersionRequest::KIND_CONTENT ? 'content' : 'tombstone',
                'manifest_id' => $row['manifest_id'] === null ? null : bin2hex((string) $row['manifest_id']),
                'reference_digest' => $row['reference_digest'] === null ? null : bin2hex((string) $row['reference_digest']),
                'key_id' => bin2hex((string) $row['key_id']),
                'received_at' => (string) $row['received_at'],
            ], $rows),
            // More may follow exactly when the page is full.
            'more' => count($rows) === $limit,
        ]);
    }

    /** @param array<string, string> $path */
    public function object(Session $session, array $path): Response
    {
        $ref = self::pathRef($path);
        $repositoryId = (string) $session->account->repositoryId;
        $size = $this->versions->objectSize($repositoryId, $ref);
        if ($size === null) {
            throw new ApiError(404, 'OBJECT_NOT_FOUND');
        }
        // Decided by the file and not by the state the reconciler recorded:
        // a file that is back after an outage is served at once. Without
        // it the server had the object and no longer does, and a restorer
        // has to say so, which "not found" would not let it.
        if ($this->store->size($repositoryId, $ref) !== $size) {
            throw new ApiError(410, 'OBJECT_LOST');
        }
        return Response::file($this->store->objectPath($repositoryId, $ref), $size);
    }

    public function usage(Session $session): Response
    {
        $usage = $this->usage->of($session->account->accountId);
        return new Response(200, [
            'quota_bytes' => $this->quotaBytes[$session->account->handle] ?? 0,
            'stored_bytes' => $usage['stored'],
            'reserved_bytes' => $usage['reserved'],
        ]);
    }

    private static function ref(Input $entry): ObjectRef
    {
        return ObjectRef::fromHex($entry->int('type', 1, 255), $entry->raw('id')) ?? throw ApiError::invalidRequest();
    }

    /** @param array<string, string> $path */
    private static function pathRef(array $path): ObjectRef
    {
        $type = $path['type'] ?? '';
        $ref = ctype_digit($type) && strlen($type) <= 3 ? ObjectRef::fromHex((int) $type, $path['object_id'] ?? null) : null;
        return $ref ?? throw new ApiError(404, 'NOT_FOUND');
    }

    /** @param array<string, string> $path */
    private static function id(array $path, string $name): string
    {
        return Input::decodeHex($path[$name] ?? null, SignedMessage::ID_LEN) ?? throw new ApiError(404, 'NOT_FOUND');
    }

    private static function queryInt(Request $request, string $name, int $min, int $max, int $default): int
    {
        $value = $request->query[$name] ?? null;
        if ($value === null) {
            return $default;
        }
        if (!ctype_digit($value) || strlen($value) > 18 || (int) $value < $min || (int) $value > $max) {
            throw ApiError::invalidRequest();
        }
        return (int) $value;
    }
}
