<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\Uploads;
use Bakkit\Server\Storage\Usage;
use Bakkit\Server\Storage\VersionRequest;

/** Plan, object, commit and read (ADR 0009, sections 2 to 6 and 8); Q03, Q04, Q06, Q11. */
final class UploadTest extends StorageTestCase
{
    public function testABackupIsStoredCommittedAndReadBack(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(3);
        $manifest = $objects[3];

        $plan = $this->plan($token, $uploadId, $objects);
        self::assertSame(200, $plan->status, json_encode($plan->body));
        self::assertSame(['upload', 'upload', 'upload', 'upload'], array_column($plan->body['objects'], 'state'));
        $charge = 3 * Usage::charge(1000) + Usage::charge(300);
        self::assertSame(['quota_bytes' => 1 << 30, 'stored_bytes' => 0, 'reserved_bytes' => $charge], $this->usage($token));

        foreach ($objects as $object) {
            $stored = $this->put($token, $uploadId, $object);
            self::assertSame([200, 'stored'], [$stored->status, $stored->body['state'] ?? null], json_encode($stored->body));
        }
        self::assertSame(['quota_bytes' => 1 << 30, 'stored_bytes' => $charge, 'reserved_bytes' => 0], $this->usage($token));
        self::assertSame([], $this->get("/api/v1/accounts/{$this->accountId()}/versions", [], $token)->body['versions']);

        $fileId = random_bytes(16);
        $commit = $this->commit($client, $token, $uploadId, [self::contentVersion($manifest, $fileId)]);
        self::assertSame(200, $commit->status, json_encode($commit->body));
        self::assertSame([['version_id' => $manifest['ref']->hex(), 'commit_seq' => 1]], $commit->body['versions']);

        $read = $this->token($client, Role::Read, Scope::Read);
        $versions = $this->get("/api/v1/accounts/{$this->accountId()}/versions", [], $read);
        self::assertSame(200, $versions->status);
        self::assertFalse($versions->body['more']);
        self::assertSame([[
            'commit_seq' => 1,
            'version_id' => $manifest['ref']->hex(),
            'file_id' => bin2hex($fileId),
            'root_id' => str_repeat('01', 16),
            'kind' => 'content',
            'manifest_id' => $manifest['ref']->hex(),
            'reference_digest' => bin2hex($manifest['digest']),
            'key_id' => bin2hex($client->keyId(Role::Device)),
            'received_at' => '2026-01-01 12:00:00.000000',
            'state' => 'retained',
            'reason' => null,
            'eligible_at' => null,
            'deletion_generation' => 0,
        ]], $versions->body['versions']);
        foreach ($objects as $object) {
            $this->assertReadable($read, $object);
        }
        self::assertSame(0, $this->rowCount('upload_objects'));
        $this->assertConsistent(settled: true);
    }

    public function testATombstoneAndLaterVersionsFollowInCommitOrder(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $fileId = random_bytes(16);
        $first = self::fileObjects(1);
        $second = self::fileObjects(1);

        $uploadId = random_bytes(16);
        $this->upload($token, $uploadId, [...$first, ...$second]);
        $commit = $this->commit($client, $token, $uploadId, [
            self::contentVersion($first[1], $fileId),
            self::contentVersion($second[1], $fileId),
            self::tombstone($fileId),
        ]);
        self::assertSame([1, 2, 3], array_column($commit->body['versions'] ?? [], 'commit_seq'), json_encode($commit->body));

        $page = $this->get("/api/v1/accounts/{$this->accountId()}/versions", ['after' => '1', 'limit' => '1'], $token);
        self::assertSame([2], array_column($page->body['versions'], 'commit_seq'));
        self::assertTrue($page->body['more']);
        $rest = $this->get("/api/v1/accounts/{$this->accountId()}/versions", ['after' => '2'], $token);
        self::assertSame(['tombstone'], array_column($rest->body['versions'], 'kind'));
        self::assertNull($rest->body['versions'][0]['manifest_id']);
        self::assertFalse($rest->body['more']);
        self::assertError(400, 'INVALID_REQUEST', $this->get("/api/v1/accounts/{$this->accountId()}/versions", ['limit' => '1001'], $token));
    }

    /** A backup run that found nothing but deleted files has no object to plan. */
    public function testDeletionsAloneAreCommittedWithoutAPlan(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $objects = $this->backUp($client, $token);
        $usage = $this->usage($token);

        $uploadId = random_bytes(16);
        $deleted = [self::tombstone(random_bytes(16)), self::tombstone(random_bytes(16))];
        $commit = $this->commit($client, $token, $uploadId, $deleted);
        self::assertSame([2, 3], array_column($commit->body['versions'] ?? [], 'commit_seq'), json_encode($commit->body));
        self::assertSame($commit->body, $this->commit($client, $token, $uploadId, $deleted)->body, 'a repeated commit');
        self::assertSame($usage, $this->usage($token), 'a deletion is charged nothing');

        // An unsigned commit under a new upload ID leaves no upload behind.
        $stray = random_bytes(16);
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->commit($client, $token, $stray, $deleted, signer: $client->withNewDevice()));
        self::assertError(404, 'UPLOAD_NOT_FOUND', $this->post(
            sprintf('/api/v1/accounts/%s/uploads/%s/abort', $this->accountId(), bin2hex($stray)),
            [],
            $token,
        ));
        $this->assertReadable($token, $objects[0]);
    }

    public function testWhatTheRepositoryHasIsNotSentOrChargedAgain(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $first = $this->backUp($client, $token, chunks: 2);
        $before = $this->usage($token);

        // A second version of the file keeps one chunk and has a new one.
        $kept = $first[0];
        $new = self::chunk();
        $manifest = self::object(ObjectRef::MANIFEST, 300, [$kept, $new]);
        $uploadId = random_bytes(16);
        $plan = $this->plan($token, $uploadId, [$kept, $new, $manifest]);
        self::assertSame(['stored', 'upload', 'upload'], array_column($plan->body['objects'], 'state'));
        self::assertSame($before['stored_bytes'], $this->usage($token)['stored_bytes']);
        self::assertSame(Usage::charge(1000) + Usage::charge(300), $this->usage($token)['reserved_bytes']);

        $this->upload($token, $uploadId, [$kept, $new, $manifest]);
        self::assertSame(200, $this->commit($client, $token, $uploadId, [self::contentVersion($manifest)])->status);
        self::assertSame(
            ['stored_bytes' => $before['stored_bytes'] + Usage::charge(1000) + Usage::charge(300), 'reserved_bytes' => 0],
            array_diff_key($this->usage($token), ['quota_bytes' => 0]),
        );
        $this->assertConsistent(settled: true);
    }

    /** Q04 */
    public function testAnExistingObjectIsNeverOverwrittenOrChargedTwice(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $original = self::chunk(2000);
        // The same ID with other bytes: a different valid ciphertext of the same plaintext, or an attack.
        $other = ['bytes' => random_bytes(1500)] + $original;

        // Two uploads plan the object while it is missing; both are told to send it.
        $firstUpload = random_bytes(16);
        $secondUpload = random_bytes(16);
        self::assertSame('upload', $this->plan($token, $firstUpload, [$original])->body['objects'][0]['state']);
        self::assertSame('upload', $this->plan($token, $secondUpload, [$other])->body['objects'][0]['state']);
        self::assertSame(Usage::charge(2000) + Usage::charge(1500), $this->usage($token)['reserved_bytes']);

        self::assertSame(200, $this->put($token, $firstUpload, $original)->status);
        $late = $this->put($token, $secondUpload, $other);
        self::assertSame([200, 'stored'], [$late->status, $late->body['state']]);
        $this->assertReadable($token, $original);
        self::assertSame(
            ['stored_bytes' => Usage::charge(2000), 'reserved_bytes' => 0],
            array_diff_key($this->usage($token), ['quota_bytes' => 0]),
        );
        self::assertSame(1, $this->rowCount('objects'));

        // Once it is stored, a plan says so and a body sent anyway changes nothing.
        $thirdUpload = random_bytes(16);
        self::assertSame('stored', $this->plan($token, $thirdUpload, [$other])->body['objects'][0]['state']);
        self::assertSame('stored', $this->put($token, $thirdUpload, $other)->body['state']);
        $this->assertReadable($token, $original);
        self::assertSame(Usage::charge(2000), $this->usage($token)['stored_bytes']);
        self::assertCount(1, $this->files('objects'));
        self::assertSame([], $this->files('staging'));
        $this->assertConsistent();
    }

    /** Q03 */
    public function testABodyLongerThanPlannedIsRefusedAfterABoundedRead(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $planned = self::chunk(1024);
        $this->plan($token, $uploadId, [$planned]);
        $tenMebibytes = str_repeat($planned['bytes'], 10240);

        // An honest length is refused before the body is touched.
        self::assertError(400, 'LENGTH_MISMATCH', $this->put($token, $uploadId, $planned, $tenMebibytes));
        // A length that lies gets one byte beyond the plan read, and no more.
        self::assertError(400, 'LENGTH_MISMATCH', $this->put($token, $uploadId, $planned, $tenMebibytes, declared: 1024));
        $stream = fopen('php://memory', 'w+b');
        fwrite($stream, $tenMebibytes);
        rewind($stream);
        try {
            $this->storage()->uploads->store($this->session($token), $uploadId, $planned['ref'], 1024, $stream);
            self::fail('a body longer than planned was accepted');
        } catch (\Bakkit\Server\ApiError $error) {
            self::assertSame('LENGTH_MISMATCH', $error->errorCode);
        }
        self::assertSame(1025, ftell($stream));
        fclose($stream);
        // Too short is as wrong as too long.
        self::assertError(400, 'LENGTH_MISMATCH', $this->put($token, $uploadId, $planned, 'short', declared: 1024));

        self::assertSame([], $this->files('staging'));
        self::assertSame([], $this->files('objects'));
        self::assertSame(0, $this->rowCount('objects'));
        self::assertSame(['stored_bytes' => 0, 'reserved_bytes' => Usage::charge(1024)], array_diff_key($this->usage($token), ['quota_bytes' => 0]));
        $this->assertConsistent(settled: true);

        // The planned bytes are still welcome.
        self::assertSame(200, $this->put($token, $uploadId, $planned)->status);
    }

    public function testBytesThatDoNotHashToThePlanAreNotStored(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $planned = self::chunk(500);
        $this->plan($token, $uploadId, [$planned]);

        self::assertError(422, 'HASH_MISMATCH', $this->put($token, $uploadId, $planned, random_bytes(500)));
        self::assertSame([], $this->files('staging'));
        self::assertSame([], $this->files('objects'));
        $this->assertConsistent(settled: true);
    }

    public function testOnlyPlannedObjectsOfTheDevicesOwnOpenUploadAreAccepted(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $planned = self::chunk();
        $this->plan($token, $uploadId, [$planned]);

        self::assertError(404, 'OBJECT_NOT_PLANNED', $this->put($token, $uploadId, self::chunk()));
        self::assertError(404, 'UPLOAD_NOT_FOUND', $this->put($token, random_bytes(16), $planned));

        // Another device of the same repository cannot continue or close it.
        $other = $client->withNewDevice();
        self::assertSame(201, $this->enroll($client, $other)->status);
        $otherToken = $this->backupToken($other);
        self::assertError(404, 'UPLOAD_NOT_FOUND', $this->put($otherToken, $uploadId, $planned));
        self::assertError(404, 'UPLOAD_NOT_FOUND', $this->plan($otherToken, $uploadId, [self::chunk()]));
        self::assertError(404, 'UPLOAD_NOT_FOUND', $this->post(
            "/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/abort',
            [],
            $otherToken,
        ));

        // A read session uploads nothing.
        $read = $this->token($client, Role::Read, Scope::Read);
        self::assertError(403, 'SCOPE_NOT_SUFFICIENT', $this->plan($read, random_bytes(16), [self::chunk()]));
        self::assertError(403, 'SCOPE_NOT_SUFFICIENT', $this->put($read, $uploadId, $planned));
        self::assertSame(401, $this->put('00' . substr($token, 2), $uploadId, $planned)->status);

        // Malformed types and IDs do not reach storage.
        $base = "/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/objects';
        self::assertError(404, 'NOT_FOUND', $this->post("$base/4/" . bin2hex(random_bytes(16)), [], $token));
        self::assertError(404, 'NOT_FOUND', $this->post("$base/1/" . bin2hex(random_bytes(16)), [], $token));
        self::assertError(404, 'NOT_FOUND', $this->post("$base/2/" . bin2hex(random_bytes(32)), [], $token));
        self::assertSame([], $this->files('objects'));
    }

    public function testReferencesMustBeKnownWellFormedAndStoredFirst(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $chunk = self::chunk();
        $list = self::object(ObjectRef::CHUNK_LIST, 200, [$chunk]);
        $manifest = self::object(ObjectRef::MANIFEST, 300, [$list]);

        // A parent whose child nobody has planned or stored.
        self::assertError(409, 'REFERENCE_UNKNOWN', $this->plan($token, $uploadId, [$manifest]));
        self::assertError(409, 'REFERENCE_UNKNOWN', $this->plan($token, $uploadId, [$list, $manifest]));
        // A parent listed before its child in one request.
        self::assertError(409, 'REFERENCE_UNKNOWN', $this->plan($token, $uploadId, [$manifest, $list, $chunk]));
        self::assertSame(0, $this->rowCount('upload_objects'), 'a refused plan leaves nothing behind');
        self::assertSame(0, $this->usage($token)['reserved_bytes']);

        // Shapes the format does not have.
        $chunkWithChild = ['children' => [$chunk]] + self::chunk();
        $listOfLists = ['children' => [$list]] + self::object(ObjectRef::CHUNK_LIST, 200, []);
        $manifestOfManifests = ['children' => [$manifest]] + self::object(ObjectRef::MANIFEST, 300, []);
        foreach ([$chunkWithChild, $listOfLists, $manifestOfManifests] as $malformed) {
            self::assertError(400, 'INVALID_REQUEST', $this->plan($token, $uploadId, [$chunk, $list, $manifest, $malformed]));
        }

        self::assertSame(200, $this->plan($token, $uploadId, [$chunk, $list, $manifest])->status);
        // A parent is published only when everything below it is stored.
        self::assertError(409, 'REFERENCES_MISSING', $this->put($token, $uploadId, $manifest));
        self::assertError(409, 'REFERENCES_MISSING', $this->put($token, $uploadId, $list));
        self::assertSame([], $this->files('objects'));
        self::assertSame([], $this->files('staging'));
        foreach ([$chunk, $list, $manifest] as $object) {
            self::assertSame(200, $this->put($token, $uploadId, $object)->status);
        }
        self::assertSame(2, $this->rowCount('object_references'));
        $this->assertConsistent();
    }

    public function testPlanningAnObjectAgainMustRepeatItsValues(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $chunk = self::chunk();
        $this->plan($token, $uploadId, [$chunk]);

        $again = $this->plan($token, $uploadId, [$chunk]);
        self::assertSame('upload', $again->body['objects'][0]['state']);
        self::assertSame(Usage::charge(1000), $this->usage($token)['reserved_bytes'], 'planned once, reserved once');
        self::assertError(409, 'PLAN_MISMATCH', $this->plan($token, $uploadId, [['bytes' => random_bytes(1000)] + $chunk]));
        self::assertError(409, 'PLAN_MISMATCH', $this->plan($token, $uploadId, [['bytes' => random_bytes(999)] + $chunk]));

        $this->put($token, $uploadId, $chunk);
        self::assertSame('stored', $this->plan($token, $uploadId, [$chunk])->body['objects'][0]['state']);
        $this->assertConsistent();
    }

    /** The edges of a stored object are fixed: no later plan gets another digest recorded for it. */
    public function testAStoredObjectCannotBePlannedWithOtherReferences(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        [$first, $second, $manifest] = $this->backUp($client, $token);
        $edges = $this->rowCount('object_references');

        $fewer = ['children' => [$first]] + $manifest;
        $swapped = ['children' => [$second, $first]] + $manifest;
        foreach ([$fewer, $swapped] as $forged) {
            self::assertError(409, 'PLAN_MISMATCH', $this->plan($token, random_bytes(16), [$forged]));
        }
        self::assertSame('stored', $this->plan($token, random_bytes(16), [$manifest])->body['objects'][0]['state']);
        self::assertSame($edges, $this->rowCount('object_references'));
        $this->assertConsistent();
    }

    public function testACommitNamesStoredManifestsAndIsSignedByTheUploadsDevice(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(1);
        [$chunk, $manifest] = $objects;
        $this->plan($token, $uploadId, $objects);
        $this->put($token, $uploadId, $chunk);
        $version = self::contentVersion($manifest);

        self::assertError(409, 'MANIFEST_NOT_STORED', $this->commit($client, $token, $uploadId, [$version]));
        $this->put($token, $uploadId, $manifest);

        $stranger = $client->withNewDevice();
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->commit($client, $token, $uploadId, [$version], signer: $stranger));
        $wrongDigest = new VersionRequest($version->versionId, $version->fileId, $version->rootId, 1, $version->manifestId, random_bytes(32));
        self::assertError(409, 'REFERENCE_MISMATCH', $this->commit($client, $token, $uploadId, [$wrongDigest]));
        $otherId = new VersionRequest(random_bytes(16), $version->fileId, $version->rootId, 1, $version->manifestId, $version->referenceDigest);
        self::assertError(400, 'INVALID_REQUEST', $this->commit($client, $token, $uploadId, [$otherId]));
        self::assertError(400, 'INVALID_REQUEST', $this->commit($client, $token, $uploadId, [$version, $version]));
        self::assertError(400, 'INVALID_REQUEST', $this->commit($client, $token, $uploadId, []));
        self::assertSame(0, $this->rowCount('versions'));

        self::assertSame(200, $this->commit($client, $token, $uploadId, [$version])->status);

        // The same manifest cannot become a second version, in any upload.
        $second = random_bytes(16);
        $this->plan($token, $second, $objects);
        self::assertError(409, 'VERSION_EXISTS', $this->commit($client, $token, $second, [$version]));
        self::assertSame(1, $this->rowCount('versions'));
        $this->assertConsistent();
    }

    public function testACommitRepeatedWithTheSameBytesReturnsTheFirstAnswer(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(1);
        $this->upload($token, $uploadId, $objects);
        $versions = [self::contentVersion($objects[1]), self::tombstone(random_bytes(16))];

        $first = $this->commit($client, $token, $uploadId, $versions);
        $again = $this->commit($client, $token, $uploadId, $versions);
        self::assertSame(200, $first->status, json_encode($first->body));
        self::assertSame([$first->status, $first->body], [$again->status, $again->body]);
        self::assertSame(2, $this->rowCount('versions'));

        self::assertError(409, 'UPLOAD_CLOSED', $this->commit($client, $token, $uploadId, [self::tombstone(random_bytes(16))]));
        self::assertError(409, 'UPLOAD_CLOSED', $this->plan($token, $uploadId, [self::chunk()]));
        self::assertError(409, 'UPLOAD_CLOSED', $this->put($token, $uploadId, $objects[0]));
        self::assertError(409, 'UPLOAD_CLOSED', $this->post(
            "/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/abort',
            [],
            $token,
        ));
        self::assertSame(2, $this->rowCount('versions'));
    }

    /** Q06 */
    public function testAnUploadOutlivesItsSessionAndCommitsOnce(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(2);
        $this->plan($token, $uploadId, $objects);
        self::assertSame(200, $this->put($token, $uploadId, $objects[0])->status);

        $this->clock->advanceSeconds(16 * 60);
        self::assertSame(401, $this->put($token, $uploadId, $objects[1])->status);
        self::assertSame(401, $this->plan($token, $uploadId, $objects)->status);

        $renewed = $this->backupToken($client);
        $plan = $this->plan($renewed, $uploadId, $objects);
        self::assertSame(['stored', 'upload', 'upload'], array_column($plan->body['objects'], 'state'));
        self::assertSame(200, $this->put($renewed, $uploadId, $objects[1])->status);
        self::assertSame(200, $this->put($renewed, $uploadId, $objects[2])->status);
        $versions = [self::contentVersion($objects[2])];
        $commit = $this->commit($client, $renewed, $uploadId, $versions);
        self::assertSame(200, $commit->status, json_encode($commit->body));

        // The answer was lost and the session ran out: the retry gets the same answer.
        $this->clock->advanceSeconds(16 * 60);
        self::assertSame(401, $this->commit($client, $renewed, $uploadId, $versions)->status);
        $again = $this->commit($client, $this->backupToken($client), $uploadId, $versions);
        self::assertSame([200, $commit->body], [$again->status, $again->body]);
        self::assertSame(1, $this->rowCount('versions'));
        $this->assertConsistent(settled: true);
    }

    public function testAnAbortedUploadGivesItsReservationsBack(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(2);
        $this->plan($token, $uploadId, $objects);
        $this->put($token, $uploadId, $objects[0]);

        $abort = "/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/abort';
        self::assertSame([200, ['state' => 'aborted']], [$this->post($abort, [], $token)->status, $this->post($abort, [], $token)->body]);
        self::assertSame(
            ['stored_bytes' => Usage::charge(1000), 'reserved_bytes' => 0],
            array_diff_key($this->usage($token), ['quota_bytes' => 0]),
            'what was stored stays stored until it is collected as an orphan',
        );
        self::assertError(409, 'UPLOAD_CLOSED', $this->put($token, $uploadId, $objects[1]));
        self::assertError(409, 'UPLOAD_CLOSED', $this->commit($client, $token, $uploadId, [self::tombstone(random_bytes(16))]));
        $this->assertConsistent(settled: true);
    }

    /** Q11 */
    public function testRequestsAndUploadsHaveBoundedCounts(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $tiny = static fn (int $count): array => array_map(static fn (): array => self::chunk(1), range(1, $count));

        self::assertError(400, 'INVALID_REQUEST', $this->plan($token, $uploadId, $tiny(Uploads::MAX_OBJECTS_PER_PLAN + 1)));
        $chunks = $tiny(Uploads::MAX_OBJECTS_PER_PLAN - 1);
        self::assertSame(200, $this->plan($token, $uploadId, $chunks)->status);

        // One object may name 4096 others, one request 8192 in all.
        $wide = static fn (int $references): array => self::object(
            ObjectRef::CHUNK_LIST,
            100,
            array_map(static fn (int $i): array => $chunks[$i % count($chunks)], range(0, $references - 1)),
        );
        self::assertError(400, 'INVALID_REQUEST', $this->plan($token, $uploadId, [$wide(Uploads::MAX_REFERENCES_PER_OBJECT + 1)]));
        self::assertError(400, 'INVALID_REQUEST', $this->plan($token, $uploadId, [$wide(4096), $wide(4096), $wide(1)]));

        memory_reset_peak_usage();
        $before = memory_get_usage();
        self::assertSame(200, $this->plan($token, $uploadId, [$wide(4096), $wide(4096)])->status);
        self::assertLessThan(24 << 20, memory_get_peak_usage() - $before, 'the largest plan request stays within a small PHP memory limit');

        // A body beyond 1 MiB is refused whatever it contains.
        $path = "/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/plan';
        self::assertError(413, 'REQUEST_TOO_LARGE', $this->send(new \Bakkit\Server\Http\Request(
            'POST',
            $path,
            [],
            '{"objects":[],"padding":"' . str_repeat('a', 1 << 20) . '"}',
            "Bearer $token",
            self::ADDRESS,
        )));

        // The upload as a whole has a ceiling too.
        $this->pdo->prepare('UPDATE uploads SET object_count = ? WHERE upload_id = ?')
            ->execute([Uploads::MAX_OBJECTS_PER_UPLOAD - 1, $uploadId]);
        self::assertSame(200, $this->plan($token, $uploadId, $tiny(1))->status);
        self::assertError(409, 'UPLOAD_TOO_LARGE', $this->plan($token, $uploadId, $tiny(1)));

        // Sizes outside what an object can be.
        $tooLarge = self::chunk(1);
        $body = ['objects' => [[
            'type' => 1, 'id' => $tooLarge['ref']->hex(), 'size' => Uploads::MAX_OBJECT_BYTES + 1,
            'sha256' => hash('sha256', ''), 'references' => [],
        ]]];
        self::assertError(400, 'INVALID_REQUEST', $this->post($path, $body, $token));
        $body['objects'][0]['size'] = 0;
        self::assertError(400, 'INVALID_REQUEST', $this->post($path, $body, $token));

        $versions = array_map(static fn (): VersionRequest => self::tombstone(random_bytes(16)), range(0, Uploads::MAX_VERSIONS_PER_COMMIT));
        self::assertError(400, 'INVALID_REQUEST', $this->commit($client, $token, $uploadId, $versions));
        array_pop($versions);
        self::assertSame(200, $this->commit($client, $token, $uploadId, $versions)->status);
        self::assertSame(Uploads::MAX_VERSIONS_PER_COMMIT, $this->rowCount('versions'));
    }

    public function testObjectsAreServedOnlyFromTheSessionsOwnRepository(): void
    {
        $this->configure(['accounts' => [['handle' => 'owner', 'alias' => ''], ['handle' => 'karel', 'alias' => 'karel']]]);
        $this->services()->sync->apply();
        $owner = $this->claimed();
        $karel = $this->claimed('karel');
        $objects = $this->backUp($owner, $this->backupToken($owner));
        $karelToken = $this->backupToken($karel, 'karel');

        self::assertError(404, 'OBJECT_NOT_FOUND', $this->download($karelToken, $objects[0], 'karel'));
        self::assertSame(401, $this->download($karelToken, $objects[0])->status, 'a token of one account opens nothing of another');
        self::assertSame([], $this->get("/api/v1/accounts/{$this->accountId('karel')}/versions", [], $karelToken)->body['versions']);
        self::assertSame(0, $this->usage($karelToken, 'karel')['stored_bytes']);

        // The other account stores the same IDs as objects of its own.
        $uploadId = random_bytes(16);
        $plan = $this->plan($karelToken, $uploadId, $objects, 'karel');
        self::assertSame(['upload', 'upload', 'upload'], array_column($plan->body['objects'], 'state'));
        $this->upload($karelToken, $uploadId, $objects, 'karel');
        self::assertSame(6, $this->rowCount('objects'));
        self::assertSame($this->usage($this->backupToken($owner))['stored_bytes'], $this->usage($karelToken, 'karel')['stored_bytes']);
        $this->assertConsistent();
    }
}
