<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Account\Session;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Response;
use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\ReferenceDigest;
use Bakkit\Server\Storage\Services as StorageServices;
use Bakkit\Server\Storage\Usage;
use Bakkit\Server\Storage\VersionRequest;
use Bakkit\Server\Tests\Support\TestClient;

/**
 * Base for the storage acceptance tests (Q01 to Q12): uploads through
 * `App::handle` with random bytes standing in for ciphertext, and a check
 * that SQL, the files and the counters agree.
 *
 * A test object is an array: `ref`, `bytes`, `children` (test objects) and
 * `digest`, its reference digest.
 */
abstract class StorageTestCase extends AccountTestCase
{
    /** @return array{ref: ObjectRef, bytes: string, children: list<array<string, mixed>>, digest: string} */
    protected static function chunk(int $size = 1000): array
    {
        return self::object(ObjectRef::CHUNK, $size, []);
    }

    /**
     * @param list<array<string, mixed>> $children
     * @return array{ref: ObjectRef, bytes: string, children: list<array<string, mixed>>, digest: string}
     */
    protected static function object(int $type, int $size, array $children): array
    {
        $ref = ObjectRef::of($type, random_bytes((int) ObjectRef::idLength($type)));
        self::assertNotNull($ref);
        return [
            'ref' => $ref,
            'bytes' => random_bytes($size),
            'children' => $children,
            'digest' => ReferenceDigest::of($ref, array_map(static fn (array $child): array => [$child['ref'], $child['digest']], $children)),
        ];
    }

    /**
     * A file version as a client stores it: chunks and the manifest that
     * lists them, children first.
     *
     * @return list<array<string, mixed>> the manifest last
     */
    protected static function fileObjects(int $chunks = 2, int $chunkSize = 1000): array
    {
        $objects = [];
        for ($i = 0; $i < $chunks; $i++) {
            $objects[] = self::chunk($chunkSize);
        }
        $objects[] = self::object(ObjectRef::MANIFEST, 300, $objects);
        return $objects;
    }

    protected function accountId(string $alias = ''): string
    {
        return $this->lookup($alias)['account_id'];
    }

    protected function backupToken(TestClient $client, string $alias = ''): string
    {
        return $this->token($client, Role::Device, Scope::Backup, $alias);
    }

    /** @param list<array<string, mixed>> $objects */
    protected function plan(string $token, string $uploadId, array $objects, string $alias = ''): Response
    {
        return $this->post("/api/v1/accounts/{$this->accountId($alias)}/uploads/" . bin2hex($uploadId) . '/plan', [
            'objects' => array_map(static fn (array $object): array => [
                'type' => $object['ref']->type,
                'id' => $object['ref']->hex(),
                'size' => strlen($object['bytes']),
                'sha256' => hash('sha256', $object['bytes']),
                'references' => array_map(
                    static fn (array $child): array => ['type' => $child['ref']->type, 'id' => $child['ref']->hex()],
                    $object['children'],
                ),
            ], $objects),
        ], $token);
    }

    /**
     * @param array<string, mixed> $object
     * @param ?string $body what is sent instead of the object's bytes
     * @param ?int $declared the Content-Length instead of the body's length
     */
    protected function put(
        string $token,
        string $uploadId,
        array $object,
        ?string $body = null,
        ?int $declared = null,
        string $alias = '',
    ): Response {
        $body ??= $object['bytes'];
        $path = sprintf(
            '/api/v1/accounts/%s/uploads/%s/objects/%d/%s',
            $this->accountId($alias),
            bin2hex($uploadId),
            $object['ref']->type,
            $object['ref']->hex(),
        );
        return $this->send(new Request('POST', $path, [], $body, "Bearer $token", self::ADDRESS, $declared ?? strlen($body)));
    }

    /**
     * Plans the objects and sends those the server asks for.
     *
     * @param list<array<string, mixed>> $objects children before parents
     */
    protected function upload(string $token, string $uploadId, array $objects, string $alias = ''): void
    {
        $plan = $this->plan($token, $uploadId, $objects, $alias);
        self::assertSame(200, $plan->status, json_encode($plan->body));
        foreach ($objects as $index => $object) {
            if ($plan->body['objects'][$index]['state'] === 'upload') {
                $stored = $this->put($token, $uploadId, $object, alias: $alias);
                self::assertSame(200, $stored->status, json_encode($stored->body));
            }
        }
    }

    /** @param array<string, mixed> $manifest */
    protected static function contentVersion(array $manifest, ?string $fileId = null, ?string $rootId = null): VersionRequest
    {
        return new VersionRequest(
            $manifest['ref']->id,
            $fileId ?? random_bytes(16),
            $rootId ?? str_repeat("\x01", 16),
            VersionRequest::KIND_CONTENT,
            $manifest['ref']->id,
            $manifest['digest'],
        );
    }

    protected static function tombstone(string $fileId, ?string $rootId = null): VersionRequest
    {
        return new VersionRequest(
            random_bytes(16),
            $fileId,
            $rootId ?? str_repeat("\x01", 16),
            VersionRequest::KIND_TOMBSTONE,
            str_repeat("\0", 16),
            str_repeat("\0", 32),
        );
    }

    /**
     * @param list<VersionRequest> $versions
     * @param ?TestClient $signer the device that signs, when it is not the one whose session is used
     */
    protected function commit(
        TestClient $client,
        string $token,
        string $uploadId,
        array $versions,
        string $alias = '',
        ?TestClient $signer = null,
    ): Response {
        $account = $this->lookup($alias);
        $message = SignedMessage::commit(
            $this->serverId(),
            (string) hex2bin($account['account_id']),
            $client->repositoryId,
            $account['epoch'],
            $client->keyId(Role::Device),
            $uploadId,
            $versions,
        );
        return $this->post("/api/v1/accounts/{$account['account_id']}/uploads/" . bin2hex($uploadId) . '/commit', [
            'versions' => array_map(static fn (VersionRequest $version): array => [
                'version_id' => bin2hex($version->versionId),
                'file_id' => bin2hex($version->fileId),
                'root_id' => bin2hex($version->rootId),
            ] + ($version->kind === VersionRequest::KIND_CONTENT
                ? ['kind' => 'content', 'manifest_id' => bin2hex($version->manifestId), 'reference_digest' => bin2hex($version->referenceDigest)]
                : ['kind' => 'tombstone']), $versions),
            'signature' => bin2hex(($signer ?? $client)->sign(Role::Device, $message)),
        ], $token);
    }

    /** Uploads one file version and commits it. Returns its objects, the manifest last. */
    protected function backUp(TestClient $client, string $token, int $chunks = 2, string $alias = ''): array
    {
        $uploadId = random_bytes(16);
        $objects = self::fileObjects($chunks);
        $this->upload($token, $uploadId, $objects, $alias);
        $commit = $this->commit($client, $token, $uploadId, [self::contentVersion($objects[$chunks])], $alias);
        self::assertSame(200, $commit->status, json_encode($commit->body));
        return $objects;
    }

    /** @param array<string, mixed> $object */
    protected function download(string $token, array $object, string $alias = ''): Response
    {
        return $this->get(
            sprintf('/api/v1/accounts/%s/objects/%d/%s', $this->accountId($alias), $object['ref']->type, $object['ref']->hex()),
            [],
            $token,
        );
    }

    /** @param array<string, mixed> $object */
    protected function assertReadable(string $token, array $object, string $alias = ''): void
    {
        $response = $this->download($token, $object, $alias);
        self::assertSame(200, $response->status, json_encode($response->body));
        self::assertNotNull($response->file);
        self::assertSame(bin2hex($object['bytes']), bin2hex((string) file_get_contents($response->file)));
        self::assertSame(strlen($object['bytes']), $response->fileSize);
    }

    /** @return array{quota_bytes: ?int, stored_bytes: int, reserved_bytes: int} */
    protected function usage(string $token, string $alias = ''): array
    {
        $response = $this->get("/api/v1/accounts/{$this->accountId($alias)}/usage", [], $token);
        self::assertSame(200, $response->status, json_encode($response->body));
        return $response->body;
    }

    /**
     * @param ?\Closure(string): void $step
     * @param ?\Closure(): int $freeBytes
     */
    protected function storage(?\Closure $step = null, ?\Closure $freeBytes = null): StorageServices
    {
        return new StorageServices($this->pdo, $this->clock, $this->config, $this->services(), $step, $freeBytes);
    }

    protected function session(string $token, string $alias = ''): Session
    {
        $session = $this->services()->sessions->authenticate((string) hex2bin($this->accountId($alias)), (string) hex2bin($token));
        self::assertNotNull($session);
        return $session;
    }

    /** @return list<string> paths of all files below the directory, relative to it */
    protected function files(string $subdirectory): array
    {
        $root = $this->storageDir . '/' . $subdirectory;
        if (!is_dir($root)) {
            return [];
        }
        $files = [];
        $iterator = new \RecursiveIteratorIterator(new \RecursiveDirectoryIterator($root, \FilesystemIterator::SKIP_DOTS));
        foreach ($iterator as $file) {
            if ($file->isFile()) {
                $files[] = substr($file->getPathname(), strlen($root) + 1);
            }
        }
        sort($files);
        return $files;
    }

    /**
     * What must hold whenever no request is in flight: the counters are the
     * sums they claim to be, every stored row has its file with the recorded
     * length and hash, and every version that is listed has all its objects.
     *
     * @param bool $settled also that no file exists without a row and no
     *        staging file without an open upload, as after the reconciler ran
     */
    protected function assertConsistent(bool $settled = false): void
    {
        $server = ['stored' => 0, 'reserved' => 0];
        foreach ($this->pdo->query('SELECT account_id FROM accounts')->fetchAll(\PDO::FETCH_COLUMN) as $accountId) {
            $stored = $this->pdo->prepare(
                'SELECT COALESCE(SUM(o.size + ?), 0) FROM objects o JOIN repositories r ON r.repository_id = o.repository_id
                  WHERE r.account_id = ?'
            );
            $stored->execute([Usage::OBJECT_OVERHEAD_BYTES, $accountId]);
            $reserved = $this->pdo->prepare("SELECT COALESCE(SUM(reserved_bytes), 0) FROM uploads WHERE account_id = ? AND state = 'open'");
            $reserved->execute([$accountId]);
            $expected = ['stored' => (int) $stored->fetchColumn(), 'reserved' => (int) $reserved->fetchColumn()];
            self::assertSame($expected, $this->storage()->usage->of((string) $accountId), 'counters of account ' . bin2hex((string) $accountId));
            $server['stored'] += $expected['stored'];
            $server['reserved'] += $expected['reserved'];
        }
        self::assertSame($server, $this->storage()->usage->ofServer(), 'counters of the server');

        $planned = $this->pdo->query(
            "SELECT u.upload_id, u.reserved_bytes,
                    (SELECT COALESCE(SUM(p.size + " . Usage::OBJECT_OVERHEAD_BYTES . "), 0) FROM upload_objects p
                      WHERE p.upload_id = u.upload_id AND p.state = 'planned') AS planned_bytes
               FROM uploads u WHERE u.state = 'open'"
        )->fetchAll();
        foreach ($planned as $upload) {
            self::assertSame((int) $upload['planned_bytes'], (int) $upload['reserved_bytes'], 'reservation of an open upload');
        }
        self::assertSame(0, (int) $this->pdo->query("SELECT COUNT(*) FROM uploads WHERE state <> 'open' AND reserved_bytes <> 0")->fetchColumn());

        $store = $this->storage()->store;
        $rows = [];
        foreach ($this->pdo->query("SELECT * FROM objects WHERE state = 'stored'")->fetchAll() as $row) {
            $ref = ObjectRef::of((int) $row['object_type'], (string) $row['object_id']);
            self::assertNotNull($ref);
            $file = $store->describe((string) $row['repository_id'], $ref);
            self::assertSame(
                ['size' => (int) $row['size'], 'sha256' => bin2hex((string) $row['sha256'])],
                $file === null ? null : ['size' => $file['size'], 'sha256' => bin2hex($file['sha256'])],
                'file of stored object ' . $ref->hex(),
            );
            $rows[] = sprintf('%s/%d/%s/%s', bin2hex((string) $row['repository_id']), $ref->type, substr($ref->hex(), 0, 2), $ref->hex());
        }

        // A stored object's references are stored: nothing committed or
        // published points at something that is not there.
        self::assertSame(0, (int) $this->pdo->query(
            "SELECT COUNT(*) FROM object_references e
               JOIN objects p ON p.repository_id = e.repository_id AND p.object_type = e.parent_type AND p.object_id = e.parent_id
               LEFT JOIN objects c ON c.repository_id = e.repository_id AND c.object_type = e.child_type AND c.object_id = e.child_id
              WHERE p.state = 'stored' AND (c.state IS NULL OR c.state <> 'stored')"
        )->fetchColumn(), 'a stored object refers to one that is not stored');
        self::assertSame(0, (int) $this->pdo->query(
            "SELECT COUNT(*) FROM versions v
               LEFT JOIN objects m ON m.repository_id = v.repository_id AND m.object_type = 2 AND m.object_id = v.manifest_id
              WHERE v.kind = 1 AND v.state <> 'purging' AND (m.state IS NULL OR m.state <> 'stored')"
        )->fetchColumn(), 'a version without its stored manifest');

        if ($settled) {
            sort($rows);
            self::assertSame($rows, $this->files('objects'), 'files and rows of stored objects');
            $open = array_map('bin2hex', $this->pdo->query("SELECT upload_id FROM uploads WHERE state = 'open'")->fetchAll(\PDO::FETCH_COLUMN));
            foreach ($this->files('staging') as $file) {
                self::assertContains(explode('/', $file)[0], $open, 'a staging file without an open upload');
            }
        }
    }
}
