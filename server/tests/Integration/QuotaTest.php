<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\PlannedObject;
use Bakkit\Server\Storage\Usage;
use Bakkit\Server\Tests\Support\TestClient;

/** Account quota, the server's limit and the free-space reserve (ADR 0009, section 5); Q01, Q02, Q09, Q12. */
final class QuotaTest extends StorageTestCase
{
    private const MIB = 1 << 20;

    /** @param array<string, int> $quotas by alias; the handle is the alias, or `owner` for the empty one */
    private function withQuotas(array $quotas, int $globalLimit = 1 << 30): void
    {
        $accounts = [];
        foreach ($quotas as $alias => $quota) {
            $accounts[] = ['handle' => $alias === '' ? 'owner' : $alias, 'alias' => $alias, 'quota_bytes' => $quota];
        }
        $this->configure([
            'accounts' => $accounts,
            'storage' => ['global_limit_bytes' => $globalLimit, 'operational_reserve_bytes' => 0],
        ]);
        $this->services()->sync->apply();
    }

    public function testWithoutALimitOnlyTheReserveOfTheDiskStopsUploads(): void
    {
        $this->configure(['storage' => ['operational_reserve_bytes' => 0]]);
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $this->backUp($client, $token, chunks: 2);
        $usage = $this->usage($token);
        self::assertNull($usage['quota_bytes']);
        self::assertGreaterThan(0, $usage['stored_bytes']);

        $this->configure(['storage' => ['operational_reserve_bytes' => 1 << 60]]);
        self::assertSame(507, $this->plan($token, random_bytes(16), [self::chunk(5000)])->status);
    }

    /** Q01 */
    public function testAFullQuotaRefusesNewReservationsAndNothingElse(): void
    {
        $this->withQuotas(['' => 8000]);
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $stored = $this->backUp($client, $token, chunks: 2);
        $used = 2 * Usage::charge(1000) + Usage::charge(300);
        self::assertSame(['quota_bytes' => 8000, 'stored_bytes' => $used, 'reserved_bytes' => 0], $this->usage($token));

        $uploadId = random_bytes(16);
        $tooLarge = self::chunk(5000);
        $refused = $this->plan($token, $uploadId, [$tooLarge]);
        self::assertSame(
            [409, ['error' => ['code' => 'QUOTA_EXCEEDED', 'required_bytes' => 5256, 'available_bytes' => 8000 - $used]]],
            [$refused->status, $refused->body],
        );
        // A batch is reserved whole or not at all.
        $small = self::chunk(100);
        self::assertSame(409, $this->plan($token, $uploadId, [$small, $tooLarge])->status);
        self::assertSame(0, $this->usage($token)['reserved_bytes']);
        self::assertSame(0, $this->rowCount('upload_objects'));

        // No reservation, no body: the server does not take the bytes first and decide later.
        self::assertSame(404, $this->put($token, $uploadId, $tooLarge)->status);
        self::assertSame([], $this->files('staging'));

        // What fits exactly is admitted, and then the account is full.
        $fits = self::chunk(8000 - $used - Usage::OBJECT_OVERHEAD_BYTES);
        self::assertSame(200, $this->plan($token, $uploadId, [$fits])->status);
        $full = $this->plan($token, $uploadId, [self::chunk(1)]);
        self::assertSame(['code' => 'QUOTA_EXCEEDED', 'required_bytes' => 257, 'available_bytes' => 0], $full->body['error']);
        self::assertSame(200, $this->put($token, $uploadId, $fits)->status);
        self::assertSame(['quota_bytes' => 8000, 'stored_bytes' => 8000, 'reserved_bytes' => 0], $this->usage($token));

        // Q12, as far as M3 has the operations: reading, recovery, device
        // management and closure go on with a full quota.
        $read = $this->token($client, Role::Read, Scope::Read);
        foreach ($stored as $object) {
            $this->assertReadable($read, $object);
        }
        self::assertCount(1, $this->get("/api/v1/accounts/{$this->accountId()}/versions", [], $read)->body['versions']);
        self::assertSame(200, $this->get("/api/v1/accounts/{$this->accountId()}/envelope")->status);
        $replacement = $client->withNewDevice();
        self::assertSame(201, $this->enroll($client, $replacement)->status);
        self::assertSame(200, $this->revoke($client, $replacement)->status);
        self::assertSame(200, $this->scheduleClosure($client)->status);
        $this->assertReadable($this->token($client, Role::Read, Scope::Read), $stored[0]);
        self::assertSame(200, $this->cancelClosure($client)->status);
        $this->assertConsistent();
    }

    public function testTheServersLimitHoldsAcrossAccounts(): void
    {
        $this->withQuotas(['' => 16 * self::MIB, 'karel' => 16 * self::MIB], globalLimit: 16 * self::MIB);
        $owner = $this->claimed();
        $karel = $this->claimed('karel');
        $ownerToken = $this->backupToken($owner);
        $karelToken = $this->backupToken($karel, 'karel');
        $large = static fn (): array => ['bytes' => str_repeat('x', 4 * self::MIB)] + self::chunk(1);

        self::assertSame(200, $this->plan($ownerToken, random_bytes(16), [$large(), $large(), $large()])->status);
        $reserved = 3 * Usage::charge(4 * self::MIB);
        $refused = $this->plan($karelToken, random_bytes(16), [$large()], 'karel');
        self::assertSame(
            ['code' => 'QUOTA_EXCEEDED', 'required_bytes' => Usage::charge(4 * self::MIB), 'available_bytes' => 16 * self::MIB - $reserved],
            $refused->body['error'],
        );
        self::assertSame(200, $this->plan($karelToken, random_bytes(16), [self::chunk(1 << 20)], 'karel')->status);
        $this->assertConsistent();
    }

    /** Q02 */
    public function testConcurrentReservationsNeverExceedTheAccountsQuota(): void
    {
        $size = 100_000;
        $this->withQuotas(['' => 7 * Usage::charge($size) + 5000]);
        $client = $this->claimed();
        $token = $this->backupToken($client);

        $answers = $this->planAtOnce(array_fill(0, 20, ['alias' => '', 'token' => $token, 'size' => $size]));

        self::assertSame(['QUOTA_EXCEEDED' => 13, 'reserved' => 7], $answers);
        self::assertSame(7 * Usage::charge($size), $this->usage($token)['reserved_bytes']);
        $this->assertConsistent();
    }

    /** Q02 */
    public function testConcurrentReservationsOfSeveralAccountsNeverExceedTheServersLimit(): void
    {
        $aliases = ['', 'karel', 'jana', 'petr'];
        $this->withQuotas(array_fill_keys($aliases, 16 * self::MIB), globalLimit: 16 * self::MIB);
        $jobs = [];
        foreach ($aliases as $alias) {
            $token = $this->backupToken($this->claimed($alias), $alias);
            array_push($jobs, ...array_fill(0, 5, ['alias' => $alias, 'token' => $token, 'size' => self::MIB]));
        }

        $answers = $this->planAtOnce($jobs);

        // Fifteen objects of 1 MiB and their overhead fit into 16 MiB, sixteen do not.
        self::assertSame(['QUOTA_EXCEEDED' => 5, 'reserved' => 15], $answers);
        self::assertSame(['stored' => 0, 'reserved' => 15 * Usage::charge(self::MIB)], $this->storage()->usage->ofServer());
        $this->assertConsistent();
    }

    /** Q09 */
    public function testADiskFullerThanTheAccountingKnowsStopsIntakeAndNothingElse(): void
    {
        $this->configure(['storage' => ['global_limit_bytes' => 1 << 30, 'operational_reserve_bytes' => 10 * self::MIB]]);
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $stored = $this->backUp($client, $token);
        $session = $this->session($token);
        $chunk = self::chunk(self::MIB);
        $planned = new PlannedObject($chunk['ref'], self::MIB, hash('sha256', $chunk['bytes'], true), []);

        // Something else filled the disk: less is free than the reserve and the object need.
        $free = 11 * self::MIB;
        $uploads = $this->storage(freeBytes: static function () use (&$free): int {
            return $free;
        })->uploads;
        try {
            $uploads->plan($session, random_bytes(16), [$planned]);
            self::fail('a reservation was made on a disk without room for it');
        } catch (ApiError $refusal) {
            self::assertSame([507, 'STORAGE_UNAVAILABLE'], [$refusal->status, $refusal->errorCode]);
        }
        self::assertSame(0, $this->usage($token)['reserved_bytes']);

        // Room for exactly one: the second has to count what the first reserved.
        $free = 11 * self::MIB + Usage::OBJECT_OVERHEAD_BYTES;
        $uploads->plan($session, random_bytes(16), [$planned]);
        $other = self::chunk(self::MIB);
        try {
            $uploads->plan($session, random_bytes(16), [new PlannedObject($other['ref'], self::MIB, random_bytes(32), [])]);
            self::fail('the same free space was promised twice');
        } catch (ApiError $refusal) {
            self::assertSame('STORAGE_UNAVAILABLE', $refusal->errorCode);
        }

        foreach ($stored as $object) {
            $this->assertReadable($token, $object);
        }
        $this->assertConsistent();
    }

    /** Q09 */
    public function testAnObjectThatCannotBeWrittenIsRefusedWholeAndCanBeSentAgain(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $stored = $this->backUp($client, $token);
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(1);
        $this->plan($token, $uploadId, $objects);

        // Staging cannot be written, as on a disk that just ran full.
        $staging = $this->storageDir . '/staging';
        rename($staging, $staging . '.away');
        touch($staging);
        $refused = $this->put($token, $uploadId, $objects[0]);
        self::assertError(507, 'STORAGE_UNAVAILABLE', $refused);
        self::assertError(409, 'MANIFEST_NOT_STORED', $this->commit($client, $token, $uploadId, [self::contentVersion($objects[1])]));
        self::assertSame(1, $this->rowCount('versions'), 'no version of a file whose objects did not arrive');
        foreach ($stored as $object) {
            $this->assertReadable($token, $object);
        }
        $this->assertConsistent();

        unlink($staging);
        rename($staging . '.away', $staging);
        $this->upload($token, $uploadId, $objects);
        self::assertSame(200, $this->commit($client, $token, $uploadId, [self::contentVersion($objects[1])])->status);
        $this->assertConsistent(settled: true);
    }

    public function testAnObjectThatCannotBePublishedLeavesNoStagingFile(): void
    {
        $client = $this->claimed();
        $token = $this->backupToken($client);
        $this->backUp($client, $token);
        $uploadId = random_bytes(16);
        $objects = self::fileObjects(1);
        $this->plan($token, $uploadId, $objects);

        // Staged and verified, then the object directory cannot be made.
        $objectsDir = $this->storageDir . '/objects';
        rename($objectsDir, $objectsDir . '.away');
        touch($objectsDir);
        try {
            $this->put($token, $uploadId, $objects[0]);
            self::fail('an object was published without its directory');
        } catch (\RuntimeException $failure) {
            self::assertSame('cannot create the object directory', $failure->getMessage());
        } finally {
            unlink($objectsDir);
            rename($objectsDir . '.away', $objectsDir);
        }
        self::assertSame([], $this->files('staging'));

        $this->upload($token, $uploadId, $objects);
        self::assertSame(200, $this->commit($client, $token, $uploadId, [self::contentVersion($objects[1])])->status);
        $this->assertConsistent(settled: true);
    }

    /**
     * Runs one plan per job in separate processes that all start at the
     * same moment.
     *
     * @param list<array{alias: string, token: string, size: int}> $jobs
     * @return array<string, int> how often each answer came, by answer
     */
    private function planAtOnce(array $jobs): array
    {
        $startAt = microtime(true) + 2.0;
        $config = [
            'accounts' => array_map(static fn ($account): array => [
                'handle' => $account->handle,
                'alias' => $account->alias,
                'quota_bytes' => $account->quotaBytes,
            ], $this->config->accounts),
            'storage' => [
                'global_limit_bytes' => $this->config->globalStorageLimitBytes,
                'operational_reserve_bytes' => $this->config->operationalReserveBytes,
            ],
        ];
        $workers = [];
        foreach ($jobs as $job) {
            $process = proc_open(
                [PHP_BINARY, dirname(__DIR__) . '/Support/plan_worker.php'],
                [0 => ['pipe', 'r'], 1 => ['pipe', 'w'], 2 => ['pipe', 'w']],
                $pipes,
            );
            self::assertIsResource($process);
            fwrite($pipes[0], json_encode([
                'storage_dir' => $this->storageDir,
                'config' => $config + ['database' => ['path' => $this->config->databasePath]],
                'now' => $this->clock->now()->format(\DATE_ATOM),
                'account_id' => $this->accountId($job['alias']),
                'token' => $job['token'],
                'size' => $job['size'],
                'start_at' => $startAt,
            ], JSON_THROW_ON_ERROR));
            fclose($pipes[0]);
            $workers[] = [$process, $pipes];
        }
        $answers = [];
        foreach ($workers as [$process, $pipes]) {
            $answer = trim((string) stream_get_contents($pipes[1]));
            $errors = (string) stream_get_contents($pipes[2]);
            fclose($pipes[1]);
            fclose($pipes[2]);
            self::assertSame(0, proc_close($process), $answer . $errors);
            $answers[$answer] = ($answers[$answer] ?? 0) + 1;
        }
        ksort($answers);
        return $answers;
    }
}
