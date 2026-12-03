<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\Usage;
use Bakkit\Server\Storage\VersionRequest;

/**
 * R03 as sixty-one days of server time with cron every evening, and Q12:
 * what the account is charged for while versions wait, are held or are
 * frozen by a closure.
 */
final class LifecycleAccountingTest extends LifecycleTestCase
{
    private const MANIFEST_CHARGE = 40 + Usage::OBJECT_OVERHEAD_BYTES;
    private const VERSION_CHARGE = 600 + 200 + 2 * Usage::OBJECT_OVERHEAD_BYTES;

    /**
     * A hundred changes of one file every day at noon for days 0 to 60,
     * cron at 23:00. Version 100 d + n is change n of day d.
     *
     * Expected at 23:00 of day 60, counted by hand:
     * - normal history: the anchor 3100 (last of day 30), the last of each
     *   of the days 31 to 59, and 6091 to 6100: 40 versions;
     * - removed: the 90 early changes of the days 0 to 30 (scheduled the
     *   same evening, due 30 days later) and the next 9 of the days 0 to 29
     *   (scheduled the evening after): 2790 + 270 = 3060;
     * - waiting: the 90 of the days 31 to 60, the 9 of the days 30 to 59,
     *   and the last versions of the days 0 to 29, each scheduled 31 days
     *   after its day when the anchor moved past it: 2700 + 270 + 30 = 3000.
     */
    public function testR03SixtyDaysOfChurnLeaveFortyVersionsAndNothingGoesEarly(): void
    {
        $this->withPolicy([]);
        $fileId = random_bytes(16);
        $manifests = [];
        for ($day = 0; $day <= 60; $day++) {
            $this->at($day, '12:00:00');
            $token = $this->backupToken($this->owner);
            $ofDay = [];
            for ($n = 0; $n < 100; $n++) {
                $ofDay[] = self::object(ObjectRef::MANIFEST, 40, []);
            }
            $uploadId = random_bytes(16);
            $this->upload($token, $uploadId, $ofDay);
            $commit = $this->commit($this->owner, $token, $uploadId, array_map(
                static fn (array $manifest): VersionRequest => self::contentVersion($manifest, $fileId),
                $ofDay,
            ));
            self::assertSame(200, $commit->status, json_encode($commit->body));
            array_push($manifests, ...$ofDay);

            $this->at($day, '23:00:00');
            $this->cron();
            if ($day === 29) {
                // Nothing has waited thirty days yet: every byte ever committed is there.
                self::assertSame(3000, $this->rowCount('objects'));
                self::assertSame(3000 * self::MANIFEST_CHARGE, $this->storage()->usage->ofServer()['stored']);
            }
            if ($day === 30) {
                // Day 0's ninety were scheduled at 23:00 of day 0 and are the first to go, now and not a run earlier.
                self::assertSame(3100 - 90, $this->rowCount('objects'));
            }
        }

        $versions = $this->pdo->query('SELECT commit_seq, state, eligible_at FROM versions ORDER BY commit_seq')->fetchAll();
        $byState = ['retained' => [], 'pending' => []];
        foreach ($versions as $version) {
            $byState[$version['state']][] = (int) $version['commit_seq'];
        }
        $expected = [3100];
        for ($day = 31; $day <= 59; $day++) {
            $expected[] = $day * 100 + 100;
        }
        array_push($expected, 6091, 6092, 6093, 6094, 6095, 6096, 6097, 6098, 6099, 6100);
        self::assertSame($expected, $byState['retained']);
        self::assertCount(40, $byState['retained']);
        self::assertCount(3000, $byState['pending']);
        self::assertCount(3040, $versions);

        // Deadlines, by the evening each group was scheduled.
        $evening = fn (int $day): int => (new \DateTimeImmutable('2026-01-01T23:00:00Z'))->modify("+$day days")->getTimestamp();
        $deadlines = array_column($versions, 'eligible_at', 'commit_seq');
        self::assertSame($evening(31 + 30), (int) $deadlines[3101], 'an early change of day 31');
        self::assertSame($evening(60 + 30), (int) $deadlines[6090], 'an early change of day 60');
        self::assertSame($evening(31 + 30), (int) $deadlines[3091], 'one of the last ten of day 30, scheduled the evening after');
        self::assertSame($evening(31 + 30), (int) $deadlines[100], 'the last of day 0, scheduled when day 1 became the anchor');
        self::assertSame($evening(60 + 30), (int) $deadlines[3000], 'the last of day 29');
        self::assertGreaterThan($this->now(), min(array_map(intval(...), array_filter($deadlines, static fn ($at): bool => $at !== null))));

        // What waits is readable, what is gone is gone, and the bytes add up.
        $this->assertRecoverable([$manifests[100 - 1], $manifests[3000 - 1], $manifests[3091 - 1], $manifests[6090 - 1], $manifests[3100 - 1]]);
        $this->assertGone([$manifests[0], $manifests[90], $manifests[2998], $manifests[3089]]);
        $bytes = $this->lifecycle()['bytes'];
        self::assertSame(
            [40 * self::MANIFEST_CHARGE, 0, 3000 * self::MANIFEST_CHARGE, 0, 3040 * self::MANIFEST_CHARGE],
            [$bytes['retained_bytes'], $bytes['held_bytes'], $bytes['pending_bytes'], $bytes['other_bytes'], $bytes['stored_bytes']],
        );
        // One line a day and reason, not one per version.
        self::assertLessThan(250, $this->rowCount('lifecycle_events'));
        $this->assertConsistent(settled: true);
    }

    public function testQ12WaitingHeldAndFrozenBytesStayChargedAndAFullAccountCanStillRecallReadAndCancel(): void
    {
        $quota = 4 * self::VERSION_CHARGE;
        $this->configure(['accounts' => [['handle' => 'owner', 'alias' => '', 'quota_bytes' => $quota]]]);
        $retained = $this->change(random_bytes(16));
        $pending = $this->change(random_bytes(16));
        $held = $this->change(random_bytes(16));
        $this->scheduleRemoval($pending[1]);
        $this->scheduleRemoval($held[1]);
        $this->recall($held[1]);
        // An upload that was planned and never committed: stored, and nobody's history.
        $token = $this->backupToken($this->owner);
        $stray = self::chunk(600);
        $this->upload($token, random_bytes(16), [$stray]);

        $status = $this->lifecycle();
        $expected = [
            'quota_bytes' => $quota,
            'stored_bytes' => 3 * self::VERSION_CHARGE + 600 + Usage::OBJECT_OVERHEAD_BYTES,
            'reserved_bytes' => 0,
            'retained_bytes' => self::VERSION_CHARGE,
            'held_bytes' => self::VERSION_CHARGE,
            'pending_bytes' => self::VERSION_CHARGE,
            'other_bytes' => 600 + Usage::OBJECT_OVERHEAD_BYTES,
        ];
        $reported = $status['bytes'];
        ksort($expected);
        ksort($reported);
        self::assertSame($expected, $reported);
        self::assertSame($status['bytes']['stored_bytes'], array_sum(array_intersect_key($status['bytes'], array_flip(['retained_bytes', 'held_bytes', 'pending_bytes', 'other_bytes']))));

        // Full: a new version does not fit, and nothing is removed to make it fit.
        $plan = $this->plan($this->backupToken($this->owner), random_bytes(16), [self::chunk(600)]);
        self::assertSame([409, 'QUOTA_EXCEEDED'], [$plan->status, $plan->body['error']['code']]);
        self::assertSame(0, $this->cron()['versions_purging']);
        self::assertSame($status['bytes'], $this->lifecycle()['bytes']);

        // The operations that save data cost no quota.
        self::assertSame('held', $this->recall($pending[1])->body['state']);
        foreach ([$retained, $pending, $held] as $version) {
            $this->assertRecoverable($version);
        }
        self::assertSame(200, $this->scheduleClosure($this->owner)->status);
        $frozen = $this->lifecycle()['bytes'];
        self::assertSame(
            [$status['bytes']['stored_bytes'], 2 * self::VERSION_CHARGE, 0],
            [$frozen['stored_bytes'], $frozen['held_bytes'], $frozen['pending_bytes']],
        );
        $this->clock->advanceSeconds(29 * self::DAY);
        $this->cron();
        // The stray upload went the way of orphans; the frozen history is charged as before.
        self::assertSame(3 * self::VERSION_CHARGE, $this->lifecycle()['bytes']['stored_bytes']);
        self::assertSame(200, $this->cancelClosure($this->owner)->status);
        foreach ([$retained, $pending, $held] as $version) {
            $this->assertRecoverable($version);
        }
        $this->assertConsistent(settled: true);
    }
}
