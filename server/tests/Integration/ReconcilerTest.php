<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\Reconciler;
use Bakkit\Server\Storage\Uploads;
use Bakkit\Server\Storage\Usage;

/** Expiry, orphans, lost files and unknown files (ADR 0009, section 7); Q07, and Q08 and Q10 as far as M3 collects anything. */
final class ReconcilerTest extends StorageTestCase
{
    public function testAnUploadNobodyTouchedForADayIsClosed(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(2);
        $this->plan($token, $uploadId, $objects);
        $this->put($token, $uploadId, $objects[0]);
        $reconciler = $this->storage()->reconciler;

        $this->clock->advanceSeconds(Uploads::LIFETIME_SECONDS - 60);
        self::assertSame(0, $reconciler->run()['uploads_expired']);
        // Using the upload keeps it alive.
        $token = $this->backupToken($client);
        $this->put($token, $uploadId, $objects[1]);
        $this->clock->advanceSeconds(Uploads::LIFETIME_SECONDS - 60);
        self::assertSame(0, $reconciler->run()['uploads_expired']);
        self::assertSame(Usage::charge(300), $this->usage($this->backupToken($client))['reserved_bytes']);

        $this->clock->advanceSeconds(120);
        self::assertSame(1, $reconciler->run()['uploads_expired']);
        $token = $this->backupToken($client);
        self::assertSame(0, $this->usage($token)['reserved_bytes']);
        self::assertError(409, 'UPLOAD_CLOSED', $this->put($token, $uploadId, $objects[2]));
        $this->assertConsistent();
    }

    /** Q07 */
    public function testAnOrphansCapacityIsReleasedOnlyOnceItsBytesAreGone(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $kept = $this->backUp($client, $token, chunks: 1);
        $uploadId = random_bytes(16);
        $orphans = self::fileObjects(2);
        $this->upload($token, $uploadId, $orphans);
        $this->post("/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/abort', [], $token);
        $committed = Usage::charge(1000) + Usage::charge(300);
        $orphaned = 2 * Usage::charge(1000) + Usage::charge(300);
        $reconciler = $this->storage()->reconciler;

        // Younger than the grace period: the client may still come back for them.
        $this->clock->advanceSeconds(Reconciler::GRACE_SECONDS - 60);
        self::assertSame(0, $reconciler->run()['orphans_purged']);
        self::assertSame($committed + $orphaned, $this->usage($this->backupToken($client))['stored_bytes']);

        // One file cannot be removed: its charge stays until it can.
        $this->clock->advanceSeconds(120);
        $stuck = dirname($this->storage()->store->objectPath($client->repositoryId, $orphans[0]['ref']));
        chmod($stuck, 0500);
        try {
            // The manifest goes, then the chunks it was the last to refer to.
            self::assertSame(2, $reconciler->run()['orphans_purged']);
            self::assertSame(0, $reconciler->run()['orphans_purged']);
            self::assertSame($committed + Usage::charge(1000), $this->usage($this->backupToken($client))['stored_bytes']);
            self::assertSame('purging', $this->pdo->query(
                'SELECT state FROM objects WHERE object_id = ' . $this->pdo->quote($orphans[0]['ref']->id)
            )->fetchColumn());
            $this->assertConsistent();
        } finally {
            chmod($stuck, 0700);
        }
        self::assertSame(1, $reconciler->run()['orphans_purged']);
        self::assertSame($committed, $this->usage($this->backupToken($client))['stored_bytes']);

        // Further cron runs change nothing, and no counter goes below zero.
        for ($run = 0; $run < 3; $run++) {
            self::assertSame(0, array_sum($reconciler->run()));
        }
        self::assertSame(['stored' => $committed, 'reserved' => 0], $this->storage()->usage->ofServer());
        foreach ($kept as $object) {
            $this->assertReadable($this->backupToken($client), $object);
        }
        $this->assertConsistent(settled: true);
    }

    /** Q10 and Q08, for the collection M3 has */
    public function testNothingAVersionOrAnOpenUploadNeedsIsCollected(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $shared = self::chunk();
        $own = self::chunk();
        $first = self::object(ObjectRef::MANIFEST, 300, [$shared]);
        $second = self::object(ObjectRef::MANIFEST, 300, [$shared, $own]);

        // The first version is committed. The second is uploaded and its upload aborted.
        $uploadId = random_bytes(16);
        $this->upload($token, $uploadId, [$shared, $first]);
        self::assertSame(200, $this->commit($client, $token, $uploadId, [self::contentVersion($first)])->status);
        $aborted = random_bytes(16);
        $this->upload($token, $aborted, [$shared, $own, $second]);
        $this->post("/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($aborted) . '/abort', [], $token);
        self::assertSame(2 * Usage::charge(1000) + 2 * Usage::charge(300), $this->usage($token)['stored_bytes'], 'the shared chunk is charged once');

        // A third upload plans the uncommitted manifest again just before the purge would take it.
        $this->clock->advanceSeconds(Reconciler::GRACE_SECONDS + 60);
        $token = $this->backupToken($client);
        $resumed = random_bytes(16);
        self::assertSame(['stored', 'stored', 'stored'], array_column($this->plan($token, $resumed, [$shared, $own, $second])->body['objects'], 'state'));
        $reconciler = $this->storage()->reconciler;
        self::assertSame(0, $reconciler->run()['orphans_purged'], 'planned by an open upload');
        self::assertSame(200, $this->commit($client, $token, $resumed, [self::contentVersion($second)])->status);
        self::assertSame(0, array_sum($reconciler->run()));
        foreach ([$shared, $own, $first, $second] as $object) {
            $this->assertReadable($token, $object);
        }

        // Had nobody come back, the second manifest and its own chunk would
        // go, and the chunk the committed version shares would stay.
        $lone = self::chunk();
        $third = self::object(ObjectRef::MANIFEST, 300, [$shared, $lone]);
        $abandoned = random_bytes(16);
        $this->upload($token, $abandoned, [$shared, $lone, $third]);
        $this->clock->advanceSeconds(Reconciler::GRACE_SECONDS + Uploads::LIFETIME_SECONDS);
        $run = $reconciler->run();
        self::assertSame([1, 2], [$run['uploads_expired'], $run['orphans_purged']]);
        $token = $this->backupToken($client);
        self::assertError(404, 'OBJECT_NOT_FOUND', $this->download($token, $third));
        self::assertError(404, 'OBJECT_NOT_FOUND', $this->download($token, $lone));
        foreach ([$shared, $own, $first, $second] as $object) {
            $this->assertReadable($token, $object);
        }
        $this->assertConsistent(settled: true);
    }

    public function testALostFileIsReportedKeptOnRecordAndReplacedByItsNextUpload(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $objects = $this->backUp($client, $token, chunks: 1);
        [$chunk, $manifest] = $objects;
        unlink($this->storage()->store->objectPath($client->repositoryId, $chunk['ref']));
        $reconciler = $this->storage()->reconciler;

        self::assertSame(1, $reconciler->run()['objects_missing']);
        self::assertSame(0, $reconciler->run()['objects_missing'], 'counted when found, not on every run');
        self::assertError(410, 'OBJECT_LOST', $this->download($token, $chunk));
        $this->assertReadable($token, $manifest);
        self::assertSame(2, $this->rowCount('objects'), 'the row stays: what was lost remains visible');
        self::assertSame(Usage::charge(1000) + Usage::charge(300), $this->usage($token)['stored_bytes']);

        // The device still has the file and backs it up again.
        $uploadId = random_bytes(16);
        $plan = $this->plan($token, $uploadId, $objects);
        self::assertSame(['upload', 'stored'], array_column($plan->body['objects'], 'state'));
        // A different ciphertext of the same chunk is as good as the lost one.
        $replacement = ['bytes' => random_bytes(900)] + $chunk;
        $uploadId = random_bytes(16);
        $this->upload($token, $uploadId, [$replacement, $manifest]);
        $this->assertReadable($token, $replacement);
        self::assertSame(
            ['stored_bytes' => Usage::charge(900) + Usage::charge(300), 'reserved_bytes' => Usage::charge(1000)],
            array_diff_key($this->usage($token), ['quota_bytes' => 0]),
        );
        $this->assertConsistent();
    }

    /** A storage that was away for a while, as a mount that dropped, must not leave intact objects marked lost. */
    public function testAFileThatIsBackAfterAnOutageIsServedAtOnceAndItsRowPutBack(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $objects = $this->backUp($client, $token, chunks: 1);
        $reconciler = $this->storage()->reconciler;
        $here = $this->storageDir . '/objects';
        $away = $this->storageDir . '/objects-away';

        rename($here, $away);
        self::assertSame(2, $reconciler->run()['objects_missing']);
        self::assertError(410, 'OBJECT_LOST', $this->download($token, $objects[0]));
        rename($away, $here);

        // Reading goes by the file, before any reconciler run has looked again.
        $this->assertReadable($token, $objects[0]);
        $run = $reconciler->run();
        self::assertSame([0, 2], [$run['objects_missing'], $run['objects_found_again']]);
        self::assertSame(0, array_sum($reconciler->run()));
        $plan = $this->plan($token, random_bytes(16), $objects);
        self::assertSame(['stored', 'stored'], array_column($plan->body['objects'], 'state'));
        $this->assertConsistent(settled: true);

        // A file of another length under the name is not the object.
        file_put_contents($this->storage()->store->objectPath($client->repositoryId, $objects[0]['ref']), 'short');
        self::assertError(410, 'OBJECT_LOST', $this->download($token, $objects[0]));
        self::assertSame(1, $reconciler->run()['objects_missing']);

        // The device backs the file up again: the damaged file gives way
        // to the upload instead of being taken for the object.
        $this->upload($token, random_bytes(16), $objects);
        $this->assertReadable($token, $objects[0]);
        self::assertSame(0, array_sum($reconciler->run()));
        $this->assertConsistent();
    }

    /**
     * Two cron runs can overlap. One works from a list in which an object
     * is still being purged, while the other has finished that purge and a
     * client has stored the object anew: its file must stay.
     */
    public function testAPurgeBegunFromAnOldListLeavesAnObjectStoredSinceThenAlone(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        [$chunk] = $this->backUp($client, $token, chunks: 1);
        $reconciler = $this->storage()->reconciler;
        $row = $this->pdo->query(
            'SELECT o.repository_id, o.object_type, o.object_id, r.account_id FROM objects o
               JOIN repositories r ON r.repository_id = o.repository_id WHERE o.object_type = 1'
        )->fetch();

        $finishPurge = new \ReflectionMethod($reconciler, 'finishPurge');
        self::assertSame(0, $finishPurge->invoke($reconciler, $row));
        $this->assertReadable($token, $chunk);
        $this->assertConsistent(settled: true);
    }

    public function testAFileWithoutARowIsRemovedAfterTheGracePeriodAndStagingWithoutAnUploadAtOnce(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $objects = $this->backUp($client, $token, chunks: 1);
        $store = $this->storage()->store;
        $unknown = ObjectRef::of(ObjectRef::CHUNK, random_bytes(32));
        self::assertNotNull($unknown);
        $path = $store->objectPath($client->repositoryId, $unknown);
        mkdir(dirname($path), 0700, true);
        file_put_contents($path, 'left by a publication that stopped after its link');
        touch($path, $this->clock->now()->getTimestamp());
        $stray = $this->storageDir . '/staging/' . bin2hex(random_bytes(16));
        mkdir($stray, 0700, true);
        file_put_contents($stray . '/1-' . bin2hex(random_bytes(32)) . '.0011223344556677', 'left by a request that stopped');
        // Not something this server wrote: left alone.
        file_put_contents($this->storageDir . '/staging/README', 'not an upload');
        $reconciler = $this->storage()->reconciler;

        $run = $reconciler->run();
        self::assertSame([1, 0], [$run['staging_removed'], $run['files_removed']]);
        self::assertFileExists($path);
        self::assertDirectoryDoesNotExist($stray);

        $this->clock->advanceSeconds(Reconciler::GRACE_SECONDS + 60);
        self::assertSame(1, $reconciler->run()['files_removed']);
        self::assertFileDoesNotExist($path);
        foreach ($objects as $object) {
            $this->assertReadable($this->backupToken($client), $object);
        }
        self::assertFileExists($this->storageDir . '/staging/README');
        unlink($this->storageDir . '/staging/README');
        $this->assertConsistent(settled: true);
    }

    public function testTheScansGoThroughEverythingInBoundedBatches(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $objects = [];
        for ($file = 0; $file < 4; $file++) {
            array_push($objects, ...$this->backUp($client, $token, chunks: 1));
        }
        $store = $this->storage()->store;
        foreach ($objects as $object) {
            unlink($store->objectPath($client->repositoryId, $object['ref']));
        }
        $reconciler = $this->storage()->reconciler;

        // Eight rows, three at a time: each run continues where the last one stopped.
        $found = [];
        for ($run = 0; $run < 4; $run++) {
            $found[] = $reconciler->findMissingFiles(3)['objects_missing'];
        }
        self::assertSame([3, 3, 2, 0], $found);

        // The same for files nobody knows.
        for ($i = 0; $i < 5; $i++) {
            $ref = ObjectRef::of(ObjectRef::CHUNK, random_bytes(32));
            self::assertNotNull($ref);
            $path = $store->objectPath($client->repositoryId, $ref);
            @mkdir(dirname($path), 0700, true);
            file_put_contents($path, 'x');
            touch($path, $this->clock->now()->getTimestamp() - Reconciler::GRACE_SECONDS - 60);
        }
        $removed = [];
        for ($run = 0; $run < 4; $run++) {
            $removed[] = $reconciler->removeUnknownFiles(2);
        }
        self::assertSame([2, 2, 1, 0], $removed);
        self::assertSame([], $this->files('objects'));
    }
}
