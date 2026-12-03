<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Storage\Usage;
use Bakkit\Server\Tests\Support\SimulatedCrash;
use PHPUnit\Framework\Attributes\DataProvider;

/**
 * D05 and D15: removal that is interrupted at any step, or done by several
 * workers at once, ends where an undisturbed run ends, and on the way
 * there a version is either readable as a whole or no longer offered.
 */
final class CollectionCrashTest extends LifecycleTestCase
{
    private const VERSION_CHARGE = 600 + 200 + 2 * Usage::OBJECT_OVERHEAD_BYTES;

    /**
     * Runs cron until it stops at the step, which it must reach. A step
     * late in a purge comes in a later run than the one that began it.
     */
    private function crashAt(string $step, int $occurrence = 1): void
    {
        $seen = 0;
        try {
            for ($run = 0; $run < 3; $run++) {
                $this->cron(function (string $reached) use ($step, $occurrence, &$seen): void {
                    if ($reached === $step && ++$seen === $occurrence) {
                        throw new SimulatedCrash($step);
                    }
                });
            }
            self::fail("cron did not reach the step $step");
        } catch (SimulatedCrash) {
        }
    }

    /** @return list<string> */
    private function eventKinds(): array
    {
        return array_map(
            static fn (int $kind): string => \Bakkit\Server\Lifecycle\EventKind::from($kind)->label(),
            array_map(intval(...), $this->pdo->query('SELECT kind FROM lifecycle_events ORDER BY event_id')->fetchAll(\PDO::FETCH_COLUMN)),
        );
    }

    public function testD15ACrashBeforeAVersionsPurgeIsDecidedLeavesItRecallable(): void
    {
        $first = $this->change(random_bytes(16));
        $second = $this->change(random_bytes(16));
        $this->scheduleRemoval($first[1]);
        $this->scheduleRemoval($second[1]);
        $this->clock->advanceSeconds(30 * self::DAY);

        $this->crashAt('versions-purging');
        self::assertSame([1, 2], $this->inState('pending'));
        $this->assertRecoverable($first);
        $this->assertRecoverable($second);
        $this->assertConsistent(settled: true);

        // The deadline is past and the owner is still in time, because nothing was decided.
        self::assertSame('held', $this->recall($first[1])->body['state']);
        self::assertSame(1, $this->cron()['versions_purging']);
        $this->assertRecoverable($first);
        $this->assertGone($second);
        self::assertSame(self::VERSION_CHARGE, $this->lifecycle()['bytes']['stored_bytes']);
        $this->assertConsistent(settled: true);
    }

    /** @return array<string, array{int, bool}> */
    public static function objectsInTheMiddle(): array
    {
        return [
            'before the first object\'s file is touched' => [1, false],
            'after the first object\'s file is removed' => [1, true],
            'between the objects of one version' => [2, false],
            'between two versions' => [3, true],
        ];
    }

    #[DataProvider('objectsInTheMiddle')]
    public function testD15ACrashBetweenObjectsIsFinishedByTheNextRun(int $occurrence, bool $fileAlreadyRemoved): void
    {
        $shared = self::chunk(600);
        $kept = $this->change(random_bytes(16), $shared);
        $doomed = [$this->change(random_bytes(16), $shared), $this->change(random_bytes(16)), $this->change(random_bytes(16))];
        foreach ($doomed as $version) {
            $this->scheduleRemoval($version[1]);
        }
        $this->clock->advanceSeconds(30 * self::DAY);

        $this->crashAt('object-purging', $occurrence);
        if ($fileAlreadyRemoved) {
            // The process died after the unlink and before the row was dropped.
            $row = $this->pdo->query("SELECT repository_id, object_type, object_id FROM objects WHERE state = 'purging'")->fetch();
            $ref = \Bakkit\Server\Storage\ObjectRef::of((int) $row['object_type'], (string) $row['object_id']);
            self::assertTrue(unlink($this->storage()->store->objectPath((string) $row['repository_id'], $ref)));
        }
        // The decision was made: the versions are not offered and cannot be recalled.
        self::assertSame([1], array_column($this->listed(), 'commit_seq'));
        self::assertError(409, 'TOO_LATE', $this->recall($doomed[1][1]));
        $this->assertRecoverable($kept);
        $this->assertConsistent();

        // Two workers take turns on what is left.
        for ($run = 0; $run < 3; $run++) {
            $this->cron();
            $this->cron();
        }
        $this->assertGone([$doomed[0][1], ...$doomed[1], ...$doomed[2]]);
        $this->assertRecoverable($kept);
        self::assertSame(self::VERSION_CHARGE, $this->lifecycle()['bytes']['stored_bytes']);
        self::assertSame(2, $this->rowCount('objects'));
        self::assertSame(1, $this->rowCount('versions'));
        // Counted once, however often the work was picked up.
        self::assertSame(
            [3],
            array_map(intval(...), $this->pdo->query('SELECT version_count FROM lifecycle_events WHERE kind = ' . \Bakkit\Server\Lifecycle\EventKind::VersionsCollected->value)->fetchAll(\PDO::FETCH_COLUMN)),
        );
        $this->assertConsistent(settled: true);
    }

    public function testD15ACrashBeforeAClosuresPurgeIsDecidedLeavesItCancellable(): void
    {
        $version = $this->change(random_bytes(16));
        self::assertSame(200, $this->scheduleClosure($this->owner)->status);
        $this->clock->advanceSeconds(30 * self::DAY);

        $this->crashAt('closure-purging');
        self::assertSame('closure_pending', $this->lookup()['state']);
        $this->assertRecoverable($version);
        self::assertSame(200, $this->cancelClosure($this->owner)->status);
        self::assertSame(0, array_sum($this->cron()));
        $this->assertRecoverable($version);
        $this->assertConsistent(settled: true);
    }

    /** @return array<string, array{string, int}> */
    public static function stepsOfAClosure(): array
    {
        return [
            'after the first object' => ['repository-object-removed', 1],
            'after the fourth object' => ['repository-object-removed', 4],
            'when the repository is forgotten' => ['repository-purged', 1],
            'when the account is closed' => ['account-closed', 1],
        ];
    }

    #[DataProvider('stepsOfAClosure')]
    public function testD15AnInterruptedClosureEndsWithTheSameMarker(string $step, int $occurrence): void
    {
        foreach ([1, 2, 3] as $n) {
            $this->change(random_bytes(16));
        }
        $account = $this->accountId();
        self::assertSame(200, $this->scheduleClosure($this->owner)->status);
        $this->clock->advanceSeconds(30 * self::DAY);

        $this->crashAt($step, $occurrence);
        self::assertSame('purging', $this->lookup()['state']);
        self::assertError(409, 'TOO_LATE', $this->cancelClosure($this->owner));
        $this->assertConsistent();

        for ($run = 0; $run < 3; $run++) {
            $this->cron();
            $this->cron();
        }
        self::assertSame(['account_id' => $account, 'epoch' => 1, 'state' => 'closed', 'repository_id' => null], $this->lookup());
        self::assertSame([], $this->files('objects'));
        self::assertSame(['stored' => 0, 'reserved' => 0], $this->storage()->usage->ofServer());
        foreach (['versions', 'objects', 'object_references', 'account_keys', 'sessions'] as $table) {
            self::assertSame(0, $this->rowCount($table), $table);
        }
        self::assertSame(['account_closed'], $this->eventKinds());
        $this->assertConsistent(settled: true);
    }

    /** @return array<string, array{string, int, bool}> step, occurrence, whether the purge is decided when it stops */
    public static function stepsOfAQuarantine(): array
    {
        return [
            'when the purge is decided' => ['quarantine-purging', 1, false],
            'after the second object' => ['repository-object-removed', 2, true],
            'when the repository is forgotten' => ['repository-purged', 1, true],
        ];
    }

    #[DataProvider('stepsOfAQuarantine')]
    public function testD15AnInterruptedQuarantinePurgeTakesTheOldRepositoryAndNothingElse(string $step, int $occurrence, bool $decided): void
    {
        $old = $this->owner;
        $this->change(random_bytes(16));
        $this->change(random_bytes(16));
        self::assertSame($old->repositoryId, $this->services()->claimReset->reset('owner'));
        $this->owner = $this->claimed();
        $new = $this->change(random_bytes(16));
        $this->clock->advanceSeconds(30 * self::DAY);

        $this->crashAt($step, $occurrence);
        $state = $this->pdo->prepare('SELECT state FROM repositories WHERE repository_id = ?');
        $state->execute([$old->repositoryId]);
        self::assertSame($decided ? 'purging' : 'retired', $state->fetchColumn());
        $this->assertRecoverable($new);
        $this->assertConsistent();

        for ($run = 0; $run < 3; $run++) {
            $this->cron();
            $this->cron();
        }
        $state->execute([$old->repositoryId]);
        self::assertSame('purged', $state->fetchColumn());
        self::assertDirectoryDoesNotExist($this->storageDir . '/objects/' . bin2hex($old->repositoryId));
        self::assertSame('active', $this->lookup()['state']);
        $this->assertRecoverable($new);
        self::assertSame(self::VERSION_CHARGE, $this->lifecycle()['bytes']['stored_bytes']);
        self::assertSame(2, $this->rowCount('objects'));
        $this->assertConsistent(settled: true);
    }

    /** Three cron processes at once, each with its own connection, on thirty versions that are due. */
    public function testD15SeveralWorkersAtOnceRemoveEachObjectOnce(): void
    {
        $shared = [self::chunk(600), self::chunk(600)];
        $kept = [$this->change(random_bytes(16), $shared[0]), $this->change(random_bytes(16))];
        $doomed = [];
        for ($n = 0; $n < 30; $n++) {
            // A third of them share a chunk with a version that stays, a third with each other.
            $doomed[] = $this->change(random_bytes(16), match ($n % 3) {
                0 => $shared[0],
                1 => $shared[1],
                default => null,
            });
            $this->scheduleRemoval($doomed[$n][1]);
        }
        $this->clock->advanceSeconds(30 * self::DAY);

        $job = ['task' => 'collect', 'batch' => 4, 'rounds' => 15];
        $done = $this->workers([$job, $job, $job]);
        $sum = static fn (string $what): int => array_sum(array_column($done, $what));
        // 30 manifests, 10 chunks of their own and the chunk only doomed
        // versions shared. A purge one worker began may be finished by
        // another worker's reconciler, which counts it as its own.
        self::assertSame(
            [30, 41, 30],
            [$sum('versions_purging'), $sum('objects_released') + $sum('orphans_purged'), $sum('versions_collected')],
        );
        self::assertSame(
            30,
            (int) $this->pdo->query('SELECT SUM(version_count) FROM lifecycle_events WHERE kind = ' . \Bakkit\Server\Lifecycle\EventKind::VersionsCollected->value)->fetchColumn(),
        );

        self::assertSame([1, 2], array_column($this->listed(), 'commit_seq'));
        foreach ($kept as $version) {
            $this->assertRecoverable($version);
        }
        $this->assertGone([$shared[1], ...array_column($doomed, 1)]);
        self::assertSame(2 * self::VERSION_CHARGE, $this->lifecycle()['bytes']['stored_bytes']);
        self::assertSame(0, array_sum($this->cron()));
        $this->assertConsistent(settled: true);
    }

    /**
     * The owner recalls twenty due versions, last to first, while two cron
     * processes collect them, first to last. Whoever has the account's row
     * first wins each version, and the loser is told.
     */
    public function testD05ARecallThatRacesTheCollectorEitherKeepsTheWholeVersionOrIsTooLate(): void
    {
        $shared = self::chunk(600);
        $versions = [];
        for ($n = 0; $n < 20; $n++) {
            $versions[$n] = $this->change(random_bytes(16), $n % 2 === 0 ? $shared : null);
            $this->scheduleRemoval($versions[$n][1]);
        }
        $this->clock->advanceSeconds(30 * self::DAY);

        $collect = ['task' => 'collect', 'batch' => 1, 'rounds' => 30];
        $versionIds = array_reverse(array_map(static fn (array $version): string => $version[1]['ref']->hex(), $versions));
        [$answers] = $this->workers([
            ['task' => 'recall', 'client' => base64_encode(serialize($this->owner)), 'version_ids' => $versionIds],
            $collect,
            $collect,
        ]);
        // Whatever a slow worker left over.
        $this->cron();
        $this->cron();

        self::assertSame([], array_diff($answers, ['held', 'TOO_LATE', 'VERSION_NOT_FOUND']), json_encode($answers));
        $held = [];
        foreach ($versions as $n => $version) {
            if ($answers[$version[1]['ref']->hex()] === 'held') {
                $held[] = $n + 1;
                // Told "held": every byte of it is there, the shared chunk included.
                $this->assertRecoverable($version);
            } else {
                $this->assertGone([$version[1]]);
                if ($n % 2 === 1) {
                    $this->assertGone([$version[0]]);
                }
            }
        }
        self::assertSame($held, $this->inState('held'));
        self::assertCount(count($held), $this->listed(), 'what was not recalled in time is not offered');
        $sharedHeld = array_filter($held, static fn (int $seq): bool => $seq % 2 === 1);
        if ($sharedHeld === []) {
            $this->assertGone([$shared]);
        }
        $this->assertConsistent(settled: true);
    }
}
