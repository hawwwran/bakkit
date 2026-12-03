<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Lifecycle\RetentionPolicy;
use PHPUnit\Framework\TestCase;

/**
 * R01 to R06, R09 and R12 as sets: the fixtures of ACCEPTANCE_TESTS.md with
 * E = 2026-01-01T00:00:00Z, a window of 24 hours, ten recent versions and a
 * horizon of 30 days. The expected sets are written out here, not computed
 * with the policy's own arithmetic. What happens to the versions outside a
 * set is the business of LifecycleTest.
 */
final class RetentionPolicyTest extends TestCase
{
    private const SECOND = 1_000_000;
    private const HOUR = 3600 * self::SECOND;
    private const DAY = 24 * self::HOUR;

    private static function origin(): int
    {
        return (new \DateTimeImmutable('2026-01-01T00:00:00Z'))->getTimestamp() * self::SECOND;
    }

    /** @return array{seq: int, at: int, tombstone: bool} */
    private static function version(int $seq, int $day, int $offset, bool $tombstone = false): array
    {
        return ['seq' => $seq, 'at' => self::origin() + $day * self::DAY + $offset, 'tombstone' => $tombstone];
    }

    /**
     * A hundred changes in a day, one a minute, the last at `$lastAt`.
     * Their numbers are `$firstSeq` to `$firstSeq + 99`.
     *
     * @return list<array{seq: int, at: int, tombstone: bool}>
     */
    private static function burst(int $firstSeq, int $day, int $lastAt): array
    {
        $versions = [];
        for ($n = 0; $n < 100; $n++) {
            $versions[] = self::version($firstSeq + $n, $day, $lastAt - (99 - $n) * 60 * self::SECOND);
        }
        return $versions;
    }

    /**
     * @param list<array{seq: int, at: int, tombstone: bool, leaving?: bool}> $versions
     * @return list<int>
     */
    private static function kept(int $day, int $offset, array $versions): array
    {
        $kept = array_keys(RetentionPolicy::retained(self::origin(), self::origin() + $day * self::DAY + $offset, $versions));
        sort($kept);
        return $kept;
    }

    /** One version at noon of day 0 (number 1), then a hundred on day 1 from 12:00 to 13:39 (numbers 2 to 101). */
    private static function burstAfterACheckpoint(): array
    {
        return [self::version(1, 0, 12 * self::HOUR), ...self::burst(2, 1, 13 * self::HOUR + 39 * 60 * self::SECOND)];
    }

    public function testR01ABurstLeavesTheCheckpointBeforeItAndItsLastTen(): void
    {
        self::assertSame(
            [1, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101],
            self::kept(1, 14 * self::HOUR, self::burstAfterACheckpoint()),
        );
    }

    public function testR02WhenTheWindowClosesOneVersionOfItStays(): void
    {
        self::assertSame([1, 101], self::kept(2, 0, self::burstAfterACheckpoint()));
    }

    public function testR03SixtyDaysOfBurstsLeaveDailyPointsTheAnchorAndTheLastTen(): void
    {
        $versions = [];
        for ($day = 0; $day <= 60; $day++) {
            array_push($versions, ...self::burst($day * 100 + 1, $day, 12 * self::HOUR));
        }
        // The last version of day d has the number 100 d + 100.
        $expected = [3100];
        for ($day = 31; $day <= 59; $day++) {
            $expected[] = $day * 100 + 100;
        }
        array_push($expected, 6091, 6092, 6093, 6094, 6095, 6096, 6097, 6098, 6099, 6100);

        $kept = self::kept(60, 23 * self::HOUR, $versions);
        self::assertCount(40, $kept);
        self::assertSame($expected, $kept);
    }

    public function testR04AFileThatNeverChangesKeepsItsOneVersion(): void
    {
        self::assertSame([1], self::kept(60, 0, [self::version(1, 0, 12 * self::HOUR)]));
    }

    /**
     * Fixed windows: eleven changes just after midnight leave ten of them
     * and the last one from before midnight. A rolling 24 hours would count
     * all twelve as recent and keep the last ten, without the checkpoint.
     */
    public function testR06AWindowBoundarySeparatesTheCheckpointFromTheRecentVersions(): void
    {
        $versions = [
            self::version(1, 0, self::DAY - 2 * self::SECOND),
            self::version(2, 0, self::DAY - 1),
        ];
        for ($n = 0; $n < 11; $n++) {
            $versions[] = self::version(3 + $n, 1, $n * self::SECOND);
        }
        self::assertSame([2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13], self::kept(1, self::HOUR, $versions));
    }

    public function testR09ContentStaysForTheHorizonAfterItsDeletionAndNotLonger(): void
    {
        $versions = [
            self::version(1, 0, 12 * self::HOUR),
            self::version(2, 1, 12 * self::HOUR),
            self::version(3, 40, 12 * self::HOUR, tombstone: true),
        ];
        // The deletion is the file's state; version 2 is what it ended.
        self::assertSame([2, 3], self::kept(41, 0, $versions));
        self::assertSame([2, 3], self::kept(70, 12 * self::HOUR - 1, $versions));
        // Thirty days after the deletion nothing asks for the content.
        self::assertSame([3], self::kept(70, 12 * self::HOUR, $versions));
        // And the deletion alone, once the content is gone, is not history.
        self::assertSame([], self::kept(70, 12 * self::HOUR, [$versions[2]]));
        self::assertSame([3], self::kept(69, 0, [$versions[2]]));
    }

    public function testR12EqualReceiveTimesAreOrderedByCommitNumber(): void
    {
        $versions = [];
        foreach ([7, 3, 12, 5, 9, 1, 11, 4, 8, 2, 10, 6] as $seq) {
            $versions[] = self::version($seq, 1, 12 * self::HOUR);
        }
        $expected = [3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        self::assertSame($expected, self::kept(1, 13 * self::HOUR, $versions));
        self::assertSame($expected, self::kept(1, 13 * self::HOUR, array_reverse($versions)));
        // In a closed window the one with the highest number is its last.
        self::assertSame([12], self::kept(2, 0, $versions));
    }

    public function testAVersionOnItsWayOutIsNotAPointOfTheHistory(): void
    {
        $versions = [
            self::version(1, 0, 10 * self::HOUR),
            self::version(2, 0, 12 * self::HOUR) + ['leaving' => true],
            self::version(3, 5, 12 * self::HOUR),
        ];
        // Day 0 is represented by the version before the one being removed.
        self::assertSame([1, 3], self::kept(6, 0, $versions));
    }

    public function testAClockThatSteppedBackDoesNotMakeAnOlderVersionTheLast(): void
    {
        // The second commit was received under an earlier time than the first.
        $versions = [self::version(5, 1, 12 * self::HOUR), self::version(6, 1, 11 * self::HOUR)];
        self::assertSame([6], self::kept(2, 0, $versions));
        self::assertSame([6], self::kept(2, 0, array_reverse($versions)));
    }

    public function testAVersionReceivedAfterNowCountsAsRecent(): void
    {
        $versions = [self::version(1, 0, 12 * self::HOUR), self::version(2, 3, 0), self::version(3, 3, self::HOUR)];
        self::assertSame([1, 2, 3], self::kept(1, 0, $versions));
    }
}
