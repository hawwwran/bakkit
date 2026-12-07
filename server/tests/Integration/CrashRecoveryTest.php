<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Storage\Reconciler;
use Bakkit\Server\Tests\Support\SimulatedCrash;
use Bakkit\Server\Tests\Support\TestClient;
use PHPUnit\Framework\Attributes\DataProvider;

/**
 * Q05: the server stops at each step between the filesystem and SQL
 * (ADR 0009, sections 3, 4 and 7). Whatever was acknowledged before stays
 * readable, a client that retries completes its backup, and when the client
 * never returns the reconciler leaves nothing behind.
 */
final class CrashRecoveryTest extends StorageTestCase
{
    private TestClient $client;
    private string $token;
    /** @var list<array<string, mixed>> a backup committed before anything goes wrong */
    private array $acknowledged;

    protected function setUp(): void
    {
        parent::setUp();
        $this->client = $this->claimed();
        $this->token = $this->backupToken($this->client);
        $this->acknowledged = $this->backUp($this->client, $this->token);
    }

    /**
     * A crash simulated inside the transaction is a throw, and `store()`
     * discards the staged file on any throw. A staging file left for the
     * reconciler is the `staged` step's, which it removes like any other.
     *
     * @return iterable<string, array{string, bool}>
     */
    public static function publicationSteps(): iterable
    {
        $steps = [
            'staged' => 'the staging file is written and nothing else',
            'before-rename' => 'inside the transaction, before the rename',
            'after-rename' => 'the file has its final name and no row',
            'before-publish-commit' => 'the row is written and not committed',
            'published' => 'everything is committed, before the staging file is discarded',
        ];
        foreach ($steps as $step => $what) {
            yield "$what; the client retries" => [$step, true];
            yield "$what; the client never returns" => [$step, false];
        }
    }

    #[DataProvider('publicationSteps')]
    public function testACrashWhileAnObjectIsPublished(string $step, bool $clientRetries): void
    {
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(1);
        [$chunk, $manifest] = $objects;
        self::assertSame(200, $this->plan($this->token, $uploadId, $objects)->status);

        $this->crashWhileStoring($step, $uploadId, $chunk);
        $this->assertConsistent();
        $this->assertAcknowledgedBackupIsReadable();

        if ($clientRetries) {
            self::assertSame(200, $this->put($this->token, $uploadId, $chunk)->status);
            self::assertSame(200, $this->put($this->token, $uploadId, $manifest)->status);
            self::assertSame(200, $this->commit($this->client, $this->token, $uploadId, [self::contentVersion($manifest)])->status);
            $this->assertReadable($this->token, $chunk);
        }

        $this->afterTheGracePeriod();
        $this->assertConsistent(settled: true);
        $this->assertAcknowledgedBackupIsReadable();
        if ($clientRetries) {
            $this->assertReadable($this->freshToken(), $chunk);
            $this->assertReadable($this->freshToken(), $manifest);
            self::assertSame(2, $this->rowCount('versions'));
        } else {
            self::assertSame(3, $this->rowCount('objects'), 'only the acknowledged backup is left');
            self::assertSame(['stored' => 3 * 256 + 2300, 'reserved' => 0], $this->storage()->usage->ofServer());
        }
    }

    /** @return iterable<string, array{string, bool}> */
    public static function commitSteps(): iterable
    {
        $steps = [
            'versions-inserted' => 'the versions are written and not committed',
            'staging-removed' => 'the staging directory is gone and the upload still open',
            'before-commit' => 'everything is written and not committed',
        ];
        foreach ($steps as $step => $what) {
            yield "$what; the client retries" => [$step, true];
            yield "$what; the client never returns" => [$step, false];
        }
    }

    #[DataProvider('commitSteps')]
    public function testACrashWhileAnUploadIsCommitted(string $step, bool $clientRetries): void
    {
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(1);
        // Planned and never sent: its reservation is open when the commit starts.
        $unsent = self::chunk();
        $this->upload($this->token, $uploadId, $objects);
        $this->plan($this->token, $uploadId, [$unsent]);
        $versions = [self::contentVersion($objects[1])];

        $message = \Bakkit\Server\Auth\SignedMessage::commit(
            $this->serverId(),
            (string) hex2bin($this->accountId()),
            $this->client->repositoryId,
            1,
            $this->client->keyId(\Bakkit\Server\Auth\Role::Device),
            $uploadId,
            $versions,
        );
        try {
            $this->storage(SimulatedCrash::at($step))->uploads->commit(
                $this->session($this->token),
                $uploadId,
                $versions,
                $this->client->sign(\Bakkit\Server\Auth\Role::Device, $message),
            );
            self::fail("the commit did not reach the step $step");
        } catch (SimulatedCrash) {
        }
        self::assertSame(1, $this->rowCount('versions'), 'a commit that was not acknowledged is not there');
        $this->assertConsistent();
        $this->assertAcknowledgedBackupIsReadable();

        if ($clientRetries) {
            $commit = $this->commit($this->client, $this->token, $uploadId, $versions);
            self::assertSame([200, 2], [$commit->status, $commit->body['versions'][0]['commit_seq'] ?? null], json_encode($commit->body));
            self::assertSame($commit->body, $this->commit($this->client, $this->token, $uploadId, $versions)->body);
        }

        $this->afterTheGracePeriod();
        $this->assertConsistent(settled: true);
        $this->assertAcknowledgedBackupIsReadable();
        self::assertSame($clientRetries ? 2 : 1, $this->rowCount('versions'));
        self::assertSame($clientRetries ? 5 : 3, $this->rowCount('objects'));
        if ($clientRetries) {
            $this->assertReadable($this->freshToken(), $objects[0]);
            $this->assertReadable($this->freshToken(), $objects[1]);
        }
    }

    public function testACrashWhileAnUploadIsAborted(): void
    {
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(2);
        $this->plan($this->token, $uploadId, $objects);
        $this->put($this->token, $uploadId, $objects[0]);

        try {
            $this->storage(SimulatedCrash::at('staging-removed'))->uploads->abort($this->session($this->token), $uploadId);
            self::fail('the abort did not reach the step');
        } catch (SimulatedCrash) {
        }
        // Still open, with its reservations: capacity is not given back by half an abort.
        self::assertSame(1256 + 556, $this->usage($this->token)['reserved_bytes']);
        $this->assertConsistent();

        self::assertSame(200, $this->put($this->token, $uploadId, $objects[1])->status);
        $abort = $this->post("/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/abort', [], $this->token);
        self::assertSame(200, $abort->status);
        self::assertSame(0, $this->usage($this->token)['reserved_bytes']);
        $this->afterTheGracePeriod();
        $this->assertConsistent(settled: true);
        self::assertSame(3, $this->rowCount('objects'));
    }

    /** @return iterable<string, array{bool}> */
    public static function purgeStops(): iterable
    {
        yield 'after the object was marked' => [false];
        yield 'after its file was removed' => [true];
    }

    #[DataProvider('purgeStops')]
    public function testACrashWhileAnOrphanIsPurged(bool $fileRemoved): void
    {
        $uploadId = random_bytes(16);
        $orphan = self::chunk();
        $this->upload($this->token, $uploadId, [$orphan]);
        $this->post("/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/abort', [], $this->token);
        $before = $this->usage($this->token)['stored_bytes'];

        // The states a stopped purge leaves: marked, with or without the file.
        $this->pdo->prepare("UPDATE objects SET state = 'purging' WHERE object_id = ?")->execute([$orphan['ref']->id]);
        if ($fileRemoved) {
            self::assertTrue($this->storage()->store->delete($this->client->repositoryId, $orphan['ref']));
        }
        self::assertSame($before, $this->usage($this->token)['stored_bytes'], 'still charged until the row is gone');
        self::assertError(404, 'OBJECT_NOT_FOUND', $this->download($this->token, $orphan));

        // While it is being purged it is neither offered as stored nor accepted again.
        $retry = random_bytes(16);
        $uploads = $this->rowCount('uploads');
        $busy = $this->plan($this->token, $retry, [$orphan]);
        self::assertSame([409, 'OBJECT_BUSY', '60'], [$busy->status, $busy->body['error']['code'], $busy->headers['Retry-After'] ?? null]);
        self::assertSame(0, $this->usage($this->token)['reserved_bytes'], 'a refused plan reserves nothing');
        self::assertSame($uploads, $this->rowCount('uploads'), 'and creates no upload');

        self::assertSame(1, $this->storage()->reconciler->run()['orphans_purged']);
        self::assertSame($before - 1256, $this->usage($this->token)['stored_bytes']);
        $this->assertConsistent();

        // After the purge the client's retry stores it again.
        $this->upload($this->token, $retry, [$orphan]);
        $this->assertReadable($this->token, $orphan);
        $this->assertConsistent();
        $this->assertAcknowledgedBackupIsReadable();
    }

    /** @param array<string, mixed> $object */
    private function crashWhileStoring(string $step, string $uploadId, array $object): void
    {
        $body = fopen('php://memory', 'w+b');
        fwrite($body, $object['bytes']);
        rewind($body);
        try {
            $this->storage(SimulatedCrash::at($step))->uploads->store(
                $this->session($this->token),
                $uploadId,
                $object['ref'],
                strlen($object['bytes']),
                $body,
            );
            self::fail("the publication did not reach the step $step");
        } catch (SimulatedCrash) {
        } finally {
            fclose($body);
        }
    }

    /**
     * A day and an hour later, with cron having run a few times. Files get
     * the test clock's time first: they were written under the real one.
     */
    private function afterTheGracePeriod(): void
    {
        foreach (['objects', 'staging'] as $subdirectory) {
            foreach ($this->files($subdirectory) as $file) {
                touch($this->storageDir . "/$subdirectory/$file", $this->clock->now()->getTimestamp());
            }
        }
        $this->clock->advanceSeconds(Reconciler::GRACE_SECONDS + 3600);
        $reconciler = $this->storage()->reconciler;
        $reconciler->run();
        $again = $reconciler->run();
        self::assertSame(0, array_sum($again), 'a second run finds nothing left to do: ' . json_encode($again));
    }

    private function freshToken(): string
    {
        return $this->backupToken($this->client);
    }

    private function assertAcknowledgedBackupIsReadable(): void
    {
        $token = $this->freshToken();
        foreach ($this->acknowledged as $object) {
            $this->assertReadable($token, $object);
        }
        $versions = $this->get("/api/v1/accounts/{$this->accountId()}/versions", [], $token)->body['versions'];
        self::assertSame($this->acknowledged[2]['ref']->hex(), $versions[0]['manifest_id']);
    }
}
