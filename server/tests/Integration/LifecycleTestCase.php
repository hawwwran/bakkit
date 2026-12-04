<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Http\Response;
use Bakkit\Server\Tests\Support\TestClient;

/**
 * Base for the retention and deletion-protection tests (R and D): the
 * server's clock is the test's, cron is a method, and what counts is
 * whether the bytes of a version can still be read.
 *
 * The repository of the default account is created at
 * 2026-01-01T00:00:00Z, the origin of the fixtures in ACCEPTANCE_TESTS.md.
 * A file version here is one chunk and its manifest.
 */
abstract class LifecycleTestCase extends StorageTestCase
{
    protected const DAY = 86400;

    protected TestClient $owner;

    /**
     * These tests jump days ahead between two calls of `cron()`. Real cron
     * runs every few minutes, so the jump stands for many runs in between
     * and the clock guard is told so. A test of the guard itself turns this
     * off.
     */
    protected bool $cronRanAllAlong = true;

    /** @var array<string, mixed> what the configuration differs in from the default, for worker processes */
    private array $overrides = [];

    protected function setUp(): void
    {
        parent::setUp();
        $this->clock->moveTo('2026-01-01T00:00:00Z');
        $this->owner = $this->claimed();
    }

    /** Moves the clock to a time of day on a day counted from the origin. */
    protected function at(int $day, string $time = '00:00:00'): void
    {
        $this->clock->moveTo((new \DateTimeImmutable('2026-01-01T00:00:00Z'))->modify("+$day days")->format('Y-m-d') . "T{$time}Z");
    }

    /** @param array<string, mixed> $overrides */
    protected function configure(array $overrides): void
    {
        $this->overrides = $overrides;
        parent::configure($overrides);
    }

    /** @param array<string, mixed> $overrides */
    protected function withPolicy(array $overrides): void
    {
        $this->configure($overrides + ['retention' => ['enabled' => true]]);
    }

    /**
     * Commits one new version of the file. Session tokens last a quarter
     * of an hour and these tests move the clock by days, so each call opens
     * its own session.
     *
     * @return list<array<string, mixed>> the version's objects: chunk, manifest
     */
    protected function change(string $fileId, ?array $sharedChunk = null): array
    {
        $token = $this->backupToken($this->owner);
        $chunk = $sharedChunk ?? self::chunk(600);
        $objects = [$chunk, self::object(\Bakkit\Server\Storage\ObjectRef::MANIFEST, 200, [$chunk])];
        $uploadId = random_bytes(16);
        $this->upload($token, $uploadId, $objects);
        $commit = $this->commit($this->owner, $token, $uploadId, [self::contentVersion($objects[1], $fileId)]);
        self::assertSame(200, $commit->status, json_encode($commit->body));
        return $objects;
    }

    protected function deleteFile(string $fileId): void
    {
        $token = $this->backupToken($this->owner);
        $commit = $this->commit($this->owner, $token, random_bytes(16), [self::tombstone($fileId)]);
        self::assertSame(200, $commit->status, json_encode($commit->body));
    }

    /**
     * One cron run of everything that prunes or removes.
     *
     * @param ?\Closure(string): void $step
     * @return array<string, int>
     */
    protected function cron(?\Closure $step = null): array
    {
        $storage = $this->storage($step);
        $done = $storage->reconciler->run();
        $storage->leases->deleteExpired();
        if ($this->cronRanAllAlong) {
            $storage->clockGuard->accept();
        }
        if ($storage->clockGuard->observe()) {
            $done += $storage->retention->run() + $storage->collector->run();
        }
        return $done;
    }

    protected function readToken(): string
    {
        return $this->token($this->owner, Role::Read, Scope::Read);
    }

    /** @return list<array<string, mixed>> every listed version, in commit order */
    protected function listed(): array
    {
        $response = $this->get("/api/v1/accounts/{$this->accountId()}/versions", [], $this->readToken());
        self::assertSame(200, $response->status, json_encode($response->body));
        self::assertFalse($response->body['more']);
        return $response->body['versions'];
    }

    /** @return list<int> commit numbers of the listed versions in the given state */
    protected function inState(string $state): array
    {
        return array_values(array_map(
            static fn (array $version): int => $version['commit_seq'],
            array_filter($this->listed(), static fn (array $version): bool => $version['state'] === $state),
        ));
    }

    /** @return array<string, mixed> the listed version with this commit number */
    protected function version(int $commitSeq): array
    {
        foreach ($this->listed() as $version) {
            if ($version['commit_seq'] === $commitSeq) {
                return $version;
            }
        }
        self::fail("version $commitSeq is not listed");
    }

    /** @param list<array<string, mixed>> $objects */
    protected function assertRecoverable(array $objects): void
    {
        $token = $this->readToken();
        foreach ($objects as $object) {
            $this->assertReadable($token, $object);
        }
    }

    /** @param list<array<string, mixed>> $objects */
    protected function assertGone(array $objects): void
    {
        $token = $this->readToken();
        foreach ($objects as $object) {
            self::assertError(404, 'OBJECT_NOT_FOUND', $this->download($token, $object));
            self::assertFileDoesNotExist($this->storage()->store->objectPath($this->owner->repositoryId, $object['ref']));
        }
    }

    /** @param array<string, mixed> $manifest */
    protected function scheduleRemoval(array $manifest, ?int $generation = null): Response
    {
        return $this->onVersion(Operation::ScheduleRemoval, 'removal', $manifest, $generation);
    }

    /** @param array<string, mixed> $manifest */
    protected function recall(array $manifest): Response
    {
        return $this->onVersion(Operation::RecallVersion, 'recall', $manifest);
    }

    /** @param array<string, mixed> $manifest */
    protected function releaseHold(array $manifest): Response
    {
        return $this->onVersion(Operation::ReleaseHold, 'release', $manifest);
    }

    /** @return array<string, mixed> */
    protected function lifecycle(): array
    {
        $response = $this->get("/api/v1/accounts/{$this->accountId()}/lifecycle", [], $this->readToken());
        self::assertSame(200, $response->status, json_encode($response->body));
        return $response->body;
    }

    /** @return list<array<string, mixed>> */
    protected function events(): array
    {
        $response = $this->get("/api/v1/accounts/{$this->accountId()}/events", [], $this->readToken());
        self::assertSame(200, $response->status, json_encode($response->body));
        return $response->body['events'];
    }

    protected function now(): int
    {
        return $this->clock->now()->getTimestamp();
    }

    /**
     * Runs `tests/Support/lifecycle_worker.php` once per job, all starting
     * at the same moment, each with its own database connection.
     *
     * @param list<array<string, mixed>> $jobs each with `task` and what the task takes
     * @return list<array<string, mixed>> what each worker printed, in the order of the jobs
     */
    protected function workers(array $jobs): array
    {
        $startAt = microtime(true) + 1.5;
        $running = [];
        foreach ($jobs as $job) {
            $process = proc_open(
                [PHP_BINARY, dirname(__DIR__) . '/Support/lifecycle_worker.php'],
                [0 => ['pipe', 'r'], 1 => ['pipe', 'w'], 2 => ['pipe', 'w']],
                $pipes,
            );
            self::assertIsResource($process);
            fwrite($pipes[0], json_encode($job + [
                'storage_dir' => $this->storageDir,
                'config' => $this->overrides + self::ROOMY_LIMITS + ['database' => ['path' => $this->config->databasePath]],
                'now' => $this->clock->now()->format(\DATE_ATOM),
                'account_id' => $this->accountId(),
                'start_at' => $startAt,
            ], JSON_THROW_ON_ERROR));
            fclose($pipes[0]);
            $running[] = [$process, $pipes];
        }
        $printed = [];
        foreach ($running as [$process, $pipes]) {
            $output = (string) stream_get_contents($pipes[1]);
            $errors = (string) stream_get_contents($pipes[2]);
            fclose($pipes[1]);
            fclose($pipes[2]);
            self::assertSame(0, proc_close($process), $output . $errors);
            $printed[] = json_decode($output, true, 8, JSON_THROW_ON_ERROR);
        }
        return $printed;
    }

    /** @param array<string, mixed> $manifest the manifest of a content version, whose ID is the version's */
    private function onVersion(Operation $operation, string $action, array $manifest, ?int $generation = null): Response
    {
        $versionId = $manifest['ref']->id;
        return $this->operate($this->owner, $operation, 'versions/' . bin2hex($versionId) . "/$action", $versionId, generation: $generation);
    }
}
