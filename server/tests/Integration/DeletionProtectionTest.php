<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Lifecycle\Leases;
use Bakkit\Server\Storage\Usage;
use Bakkit\Server\Tests\TestEnvironment;
use PHPUnit\Framework\Attributes\DataProvider;

/**
 * D01 to D09, D14, D16 and D18: nothing a client asks for and nothing the
 * server decides by itself removes committed data before the delay the
 * server's configuration and the server's clock give it.
 */
final class DeletionProtectionTest extends LifecycleTestCase
{
    private const VERSION_CHARGE = 600 + 200 + 2 * Usage::OBJECT_OVERHEAD_BYTES;

    /** @return array<string, array{int}> */
    public static function delays(): array
    {
        return ['the default of 30 days' => [30], 'the shortest allowed, 14 days' => [14]];
    }

    #[DataProvider('delays')]
    public function testD01ARemovalTheOwnerAsksForWaitsOutTheWholeDelay(int $days): void
    {
        $this->configure(['deletion_protection_days' => $days]);
        $kept = $this->change(random_bytes(16));
        $doomed = $this->change(random_bytes(16));
        $this->at(1, '12:00:00');
        $requestedAt = $this->now();

        $answer = $this->scheduleRemoval($doomed[1]);
        self::assertSame(200, $answer->status, json_encode($answer->body));
        self::assertSame(
            ['version_id' => $doomed[1]['ref']->hex(), 'state' => 'pending', 'reason' => 'requested', 'eligible_at' => $requestedAt + $days * self::DAY, 'deletion_generation' => 1],
            $answer->body,
        );
        self::assertSame($answer->body['eligible_at'], $this->version(2)['eligible_at']);
        self::assertSame(2 * self::VERSION_CHARGE, $this->lifecycle()['bytes']['stored_bytes']);

        // One second before the deadline, however often cron runs.
        $this->at(1 + $days, '11:59:59');
        for ($run = 0; $run < 3; $run++) {
            self::assertSame(0, array_sum($this->cron()));
        }
        self::assertSame('pending', $this->version(2)['state']);
        $this->assertRecoverable($doomed);

        $this->at(1 + $days, '12:00:00');
        $done = $this->cron();
        self::assertSame([1, 2, 1], [$done['versions_purging'], $done['objects_released'], $done['versions_collected']]);
        self::assertSame([1], array_column($this->listed(), 'commit_seq'));
        $this->assertGone($doomed);
        $this->assertRecoverable($kept);
        self::assertSame(self::VERSION_CHARGE, $this->lifecycle()['bytes']['stored_bytes']);
        self::assertSame(0, array_sum($this->cron()));
        $this->assertConsistent(settled: true);
    }

    public function testTheNumberOfACollectedVersionIsNotGivenAgain(): void
    {
        $this->change(random_bytes(16));
        $latest = $this->change(random_bytes(16));
        $this->scheduleRemoval($latest[1]);
        $this->clock->advanceSeconds(30 * self::DAY);
        $this->cron();
        $this->cron();
        self::assertSame([1], array_column($this->listed(), 'commit_seq'));

        // The status still names it: a device that made it does not take
        // the server for one that went back.
        $status = $this->lifecycle();
        self::assertSame(2, $status['last_commit_seq']);
        self::assertSame(max(array_column($this->events(), 'event_id')), $status['last_event_id']);

        // A client that has read up to 2 asks for what comes after 2.
        $this->change(random_bytes(16));
        self::assertSame([1, 3], array_column($this->listed(), 'commit_seq'));
        self::assertSame(3, $this->lifecycle()['last_commit_seq']);
    }

    public function testD02VersionsRetentionPrunesStayRecoverableForTheDelay(): void
    {
        $this->withPolicy([]);
        $fileId = random_bytes(16);
        $this->at(0, '12:00:00');
        $versions = [1 => $this->change($fileId)];
        $this->at(1, '12:00:00');
        for ($n = 2; $n <= 101; $n++) {
            $versions[$n] = $this->change($fileId);
            $this->clock->advanceSeconds(60);
        }

        $this->at(1, '14:00:00');
        $done = $this->cron();
        self::assertSame(90, $done['versions_scheduled']);
        self::assertSame([1, ...range(92, 101)], $this->inState('retained'));
        self::assertSame(range(2, 91), $this->inState('pending'));
        $deadline = $this->now() + 30 * self::DAY;
        foreach (range(2, 91) as $seq) {
            $pending = $this->version($seq);
            self::assertSame(['retention', $deadline], [$pending['reason'], $pending['eligible_at']]);
        }
        // Normal history is eleven versions; what is stored is all of them.
        $status = $this->lifecycle();
        self::assertSame(['retained' => 11, 'pending' => 90, 'held' => 0, 'purging' => 0, 'next_eligible_at' => $deadline], $status['versions']);
        self::assertSame(
            [11 * self::VERSION_CHARGE, 0, 90 * self::VERSION_CHARGE, 0, 101 * self::VERSION_CHARGE],
            [$status['bytes']['retained_bytes'], $status['bytes']['held_bytes'], $status['bytes']['pending_bytes'], $status['bytes']['other_bytes'], $status['bytes']['stored_bytes']],
        );
        // One line for the run, not ninety.
        self::assertSame(
            [['versions_scheduled', 'retention', 90, $deadline]],
            array_map(static fn (array $e): array => [$e['kind'], $e['reason'], $e['version_count'], $e['eligible_at']], $this->events()),
        );

        $this->at(31, '13:59:59');
        $this->cron();
        foreach ([2, 47, 91] as $seq) {
            $this->assertRecoverable($versions[$seq]);
        }
        self::assertCount(101, $this->listed());

        $this->at(31, '14:00:00');
        $collected = 0;
        for ($run = 0; $run < 3; $run++) {
            $collected += $this->cron()['versions_collected'];
        }
        self::assertSame(90, $collected);
        foreach ([2, 47, 91] as $seq) {
            $this->assertGone($versions[$seq]);
        }
        foreach ([1, 92, 101] as $seq) {
            $this->assertRecoverable($versions[$seq]);
        }
        $this->assertConsistent(settled: true);
    }

    public function testD03ARecalledVersionIsHeldUntilTheOwnerReleasesIt(): void
    {
        $this->withPolicy([]);
        $fileId = random_bytes(16);
        $this->at(0, '12:00:00');
        $old = $this->change($fileId);
        $this->at(0, '13:00:00');
        $older = $this->change($fileId);
        $this->at(1, '12:00:00');
        $latest = $this->change($fileId);
        // Day 0 keeps its last version; the first one is pruned.
        $this->cron();
        self::assertSame([1], $this->inState('pending'));
        $deadline = $this->version(1)['eligible_at'];

        // One second before the deadline.
        $this->clock->moveTo(gmdate('Y-m-d\TH:i:s\Z', $deadline - 1));
        $recalled = $this->recall($old[1]);
        self::assertSame(200, $recalled->status, json_encode($recalled->body));
        self::assertSame(['held', null, null, 2], [$recalled->body['state'], $recalled->body['reason'], $recalled->body['eligible_at'], $recalled->body['deletion_generation']]);
        self::assertSame(200, $this->recall($old[1])->status, 'recalling again changes nothing');
        self::assertSame(2, $this->version(1)['deletion_generation']);

        // Neither retention nor collection touches it, however long it takes.
        $this->clock->advanceSeconds(40 * self::DAY);
        for ($run = 0; $run < 3; $run++) {
            $this->cron();
        }
        self::assertSame([1], $this->inState('held'));
        $this->assertRecoverable($old);
        self::assertSame(self::VERSION_CHARGE, $this->lifecycle()['bytes']['held_bytes']);
        self::assertError(409, 'VERSION_HELD', $this->scheduleRemoval($old[1]));

        // Released, it is not in the normal history and starts a full delay now.
        $released = $this->releaseHold($old[1]);
        self::assertSame(200, $released->status, json_encode($released->body));
        self::assertSame(['pending', 'released', $this->now() + 30 * self::DAY], [$released->body['state'], $released->body['reason'], $released->body['eligible_at']]);
        $this->clock->advanceSeconds(30 * self::DAY - 1);
        $this->cron();
        $this->assertRecoverable($old);
        $this->clock->advanceSeconds(1);
        $this->cron();
        $this->assertGone([$old[1]]);
        // By now day 0 is behind the horizon and its last version went the
        // same way; the file's current version is what stays.
        $this->assertGone([$older[1]]);
        $this->assertRecoverable($latest);
        // The second `versions_scheduled` is day 0's last version leaving the history.
        self::assertSame(
            ['versions_scheduled', 'version_recalled', 'versions_scheduled', 'hold_released', 'versions_collected'],
            array_column($this->events(), 'kind'),
        );
        $this->assertConsistent();
    }

    public function testD03AReleasedVersionTheHistoryStillNeedsIsRetainedAgain(): void
    {
        $version = $this->change(random_bytes(16));
        self::assertError(409, 'VERSION_NOT_PENDING', $this->recall($version[1]));
        self::assertSame(200, $this->scheduleRemoval($version[1])->status);
        self::assertSame('held', $this->recall($version[1])->body['state']);
        // The file's only version is its current state.
        $released = $this->releaseHold($version[1]);
        self::assertSame(['retained', null, null], [$released->body['state'], $released->body['reason'], $released->body['eligible_at']]);
        $this->clock->advanceSeconds(90 * self::DAY);
        $this->cron();
        $this->assertRecoverable($version);
    }

    public function testD04AChunkTwoVersionsShareStaysWhileOneOfThemDoes(): void
    {
        $shared = self::chunk(600);
        $first = $this->change(random_bytes(16), $shared);
        $second = $this->change(random_bytes(16), $shared);
        self::assertSame(600 + 2 * 200 + 3 * Usage::OBJECT_OVERHEAD_BYTES, $this->lifecycle()['bytes']['stored_bytes']);

        self::assertSame(200, $this->scheduleRemoval($first[1])->status);
        // Counted once, under the stronger reason.
        $bytes = $this->lifecycle()['bytes'];
        self::assertSame([600 + 200 + 2 * Usage::OBJECT_OVERHEAD_BYTES, 200 + Usage::OBJECT_OVERHEAD_BYTES], [$bytes['retained_bytes'], $bytes['pending_bytes']]);

        $this->clock->advanceSeconds(30 * self::DAY);
        $done = $this->cron();
        self::assertSame([1, 1], [$done['versions_purging'], $done['objects_released']]);
        $this->assertGone([$first[1]]);
        $this->assertRecoverable($second);
        self::assertSame(0, array_sum($this->cron()));

        // The last version that needs the chunk takes it along.
        self::assertSame(200, $this->scheduleRemoval($second[1])->status);
        $this->clock->advanceSeconds(30 * self::DAY);
        self::assertSame(2, $this->cron()['objects_released']);
        $this->assertGone($second);
        self::assertSame(0, $this->lifecycle()['bytes']['stored_bytes']);
        $this->assertConsistent(settled: true);
    }

    public function testD06AskingAgainOrWithOtherNumbersMovesNoDeadline(): void
    {
        $version = $this->change(random_bytes(16));
        $first = $this->scheduleRemoval($version[1])->body;

        $this->clock->advanceSeconds(10 * self::DAY);
        $again = $this->scheduleRemoval($version[1]);
        self::assertSame(200, $again->status);
        self::assertSame($first, $again->body, 'the same schedule, not a new one');

        // A request cannot carry a deadline: fields it invents are not read.
        $forged = $this->operate(
            $this->owner,
            \Bakkit\Server\Auth\Operation::ScheduleRemoval,
            'versions/' . $version[1]['ref']->hex() . '/removal',
            $version[1]['ref']->id,
            ['eligible_at' => $this->now(), 'requested_at' => 0, 'deletion_protection_days' => 0],
        );
        self::assertContains($forged->status, [200, 400]);
        self::assertSame($first['eligible_at'], $this->version(1)['eligible_at']);

        // A signature made for an older state of the account is refused.
        self::assertError(409, 'STALE_STATE', $this->scheduleRemoval($version[1], generation: 0));
        self::assertError(404, 'VERSION_NOT_FOUND', $this->scheduleRemoval(self::object(2, 10, [])));

        // A job that read the version as due and then lost the race to a recall changes nothing.
        $this->clock->advanceSeconds(20 * self::DAY);
        $storage = $this->storage();
        self::assertSame('held', $this->recall($version[1])->body['state']);
        self::assertFalse($storage->lifecycle->beginPurge($this->owner->repositoryId, 1));
        self::assertSame(0, $storage->collector->beginVersionPurges(100));
        $this->assertRecoverable($version);
    }

    public function testD07AShorterDelayNeverShortensADeadlineAndALongerOneExtendsIt(): void
    {
        $long = $this->change(random_bytes(16));
        $deadline = $this->scheduleRemoval($long[1])->body['eligible_at'];
        self::assertSame($this->now() + 30 * self::DAY, $deadline);

        $this->configure(['deletion_protection_days' => 14]);
        $short = $this->change(random_bytes(16));
        self::assertSame($this->now() + 14 * self::DAY, $this->scheduleRemoval($short[1])->body['eligible_at'], 'a new request uses the new delay');
        self::assertSame($deadline, $this->version(1)['eligible_at']);

        $this->clock->advanceSeconds(14 * self::DAY);
        $this->cron();
        $this->assertRecoverable($long);
        $this->assertGone($short);

        // Raised again before the first deadline: a version scheduled under
        // 14 days now waits 30 from its request.
        $third = $this->change(random_bytes(16));
        $this->scheduleRemoval($third[1]);
        $this->configure(['deletion_protection_days' => 30]);
        $this->clock->advanceSeconds(14 * self::DAY);
        $this->cron();
        $this->assertRecoverable($third);
        $this->assertRecoverable($long);
        $this->clock->advanceSeconds(2 * self::DAY);
        $this->cron();
        $this->assertGone($long);
        $this->assertRecoverable($third);
        $this->clock->advanceSeconds(14 * self::DAY);
        $this->cron();
        $this->assertGone($third);

        foreach ([13, 31, 0, -1] as $days) {
            try {
                TestEnvironment::config($this->storageDir, ['deletion_protection_days' => $days]);
                self::fail("a delay of $days days was accepted");
            } catch (ConfigError $error) {
                self::assertStringContainsString('between ' . Config::MIN_DELETION_PROTECTION_DAYS, $error->getMessage());
            }
        }
    }

    public function testD08AFullQuotaDoesNotHurryCollection(): void
    {
        $quota = 3 * self::VERSION_CHARGE;
        $this->configure(['accounts' => [['handle' => 'owner', 'alias' => '', 'quota_bytes' => $quota]]]);
        $versions = [$this->change(random_bytes(16)), $this->change(random_bytes(16)), $this->change(random_bytes(16))];
        foreach ($versions as $version) {
            self::assertSame(200, $this->scheduleRemoval($version[1])->status);
        }

        // Everything is on its way out and the account is still full.
        $token = $this->backupToken($this->owner);
        $plan = $this->plan($token, random_bytes(16), [self::chunk(600)]);
        self::assertSame(
            [409, ['code' => 'QUOTA_EXCEEDED', 'required_bytes' => 600 + Usage::OBJECT_OVERHEAD_BYTES, 'available_bytes' => 0]],
            [$plan->status, $plan->body['error']],
        );
        self::assertSame(0, array_sum($this->cron()), 'no collection because of a refused upload');
        self::assertSame(3 * self::VERSION_CHARGE, $this->lifecycle()['bytes']['pending_bytes']);

        // Reading and recalling work on a full account.
        foreach ($versions as $version) {
            $this->assertRecoverable($version);
        }
        self::assertSame('held', $this->recall($versions[0][1])->body['state']);
        self::assertSame(409, $this->plan($this->backupToken($this->owner), random_bytes(16), [self::chunk(600)])->status);

        $this->clock->advanceSeconds(30 * self::DAY);
        $this->cron();
        $this->assertRecoverable($versions[0]);
        self::assertSame(200, $this->plan($this->backupToken($this->owner), random_bytes(16), [self::chunk(600)])->status);
    }

    public function testD09ACommittedObjectThatLosesItsReferencesIsNotGarbage(): void
    {
        $withoutEdges = $this->change(random_bytes(16));
        $withoutVersion = $this->change(random_bytes(16));
        // An upload that was never committed, for comparison.
        $token = $this->backupToken($this->owner);
        $orphan = self::chunk(600);
        $uploadId = random_bytes(16);
        $this->upload($token, $uploadId, [$orphan]);
        self::assertSame(200, $this->post("/api/v1/accounts/{$this->accountId()}/uploads/" . bin2hex($uploadId) . '/abort', [], $token)->status);

        // Damage to the database: the edges of one manifest and the row of another version.
        $this->pdo->prepare('DELETE FROM object_references WHERE parent_id = ?')->execute([$withoutEdges[1]['ref']->id]);
        $this->pdo->prepare('DELETE FROM versions WHERE version_id = ?')->execute([$withoutVersion[1]['ref']->id]);

        $this->clock->advanceSeconds(3 * self::DAY);
        for ($run = 0; $run < 3; $run++) {
            $this->cron();
        }
        $this->clock->advanceSeconds(60 * self::DAY);
        $this->cron();
        // The chunk and the manifest nothing points at any more are still there.
        $this->assertRecoverable($withoutEdges);
        $this->assertRecoverable($withoutVersion);
        $this->assertGone([$orphan]);
        self::assertSame(200, $this->get("/api/v1/accounts/{$this->accountId()}/envelope")->status);
    }

    public function testD14AReadLeaseHoldsCollectionBackForABoundedTime(): void
    {
        $version = $this->change(random_bytes(16));
        $this->scheduleRemoval($version[1]);
        $this->clock->advanceSeconds(30 * self::DAY - 60);

        $leases = "/api/v1/accounts/{$this->accountId()}/leases";
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->post($leases));
        $lease = $this->post($leases, [], $this->readToken());
        self::assertSame(201, $lease->status, json_encode($lease->body));
        self::assertSame([$this->now() + Leases::LIFETIME_SECONDS, Leases::LIFETIME_SECONDS], [$lease->body['expires_at'], $lease->body['lifetime_seconds']]);

        // The deadline passes while an export is reading.
        $this->clock->advanceSeconds(600);
        self::assertSame(0, array_sum($this->cron()));
        $this->assertRecoverable($version);

        $renewed = $this->post("$leases/{$lease->body['lease_id']}/renew", [], $this->readToken());
        self::assertSame($this->now() + Leases::LIFETIME_SECONDS, $renewed->body['expires_at']);
        $this->clock->advanceSeconds(Leases::LIFETIME_SECONDS - 1);
        self::assertSame(0, array_sum($this->cron()));
        $this->assertRecoverable($version);

        // Not renewed, it ends, and so does the protection.
        $this->clock->advanceSeconds(1);
        self::assertError(404, 'LEASE_NOT_FOUND', $this->post("$leases/{$lease->body['lease_id']}/renew", [], $this->readToken()));
        self::assertSame(1, $this->cron()['versions_purging']);
        $this->assertGone($version);
    }

    public function testD14LeasesAreFewAndCannotBeRenewedForever(): void
    {
        $version = $this->change(random_bytes(16));
        $this->scheduleRemoval($version[1]);
        $this->clock->advanceSeconds(30 * self::DAY);
        $leases = "/api/v1/accounts/{$this->accountId()}/leases";
        $opened = [];
        for ($n = 0; $n < Leases::MAX_PER_ACCOUNT; $n++) {
            $opened[] = $this->post($leases, [], $this->readToken())->body['lease_id'];
        }
        self::assertError(409, 'TOO_MANY_LEASES', $this->post($leases, [], $this->readToken()));
        foreach (array_slice($opened, 1) as $leaseId) {
            self::assertSame(200, $this->post("$leases/$leaseId/release", [], $this->readToken())->status);
        }

        // Renewed every half hour, the first lease still ends three days after it was opened.
        $openedAt = $this->now();
        $expiresAt = 0;
        while ($this->now() < $openedAt + Leases::MAX_AGE_SECONDS - 1800) {
            $this->clock->advanceSeconds(1800);
            $renewed = $this->post("$leases/{$opened[0]}/renew", [], $this->readToken())->body;
            $expiresAt = $renewed['expires_at'];
            self::assertSame(0, $this->cron()['versions_purging'] ?? 0);
        }
        self::assertSame($openedAt + Leases::MAX_AGE_SECONDS, $expiresAt);
        // The last renewal got the half hour that was left, and said so.
        self::assertSame(1800, $renewed['lifetime_seconds']);
        $this->clock->moveTo(gmdate('Y-m-d\TH:i:s\Z', $expiresAt));
        self::assertError(404, 'LEASE_NOT_FOUND', $this->post("$leases/{$opened[0]}/renew", [], $this->readToken()));
        self::assertSame(1, $this->cron()['versions_purging']);
        $this->assertGone($version);
    }

    public function testD16ADeletedFileKeepsItsContentForTheHorizonAndThenForTheDelay(): void
    {
        $this->withPolicy([]);
        $deleted = random_bytes(16);
        $this->at(0, '12:00:00');
        $content = $this->change($deleted);
        $untouched = $this->change(random_bytes(16));
        $this->at(5, '12:00:00');
        $this->deleteFile($deleted);

        // 30 days after the deletion less a second: still normal history.
        $this->at(35, '11:59:59');
        $this->cron();
        self::assertSame([1, 2, 3], $this->inState('retained'));

        $this->at(35, '12:00:00');
        self::assertSame(1, $this->cron()['versions_scheduled']);
        $pending = $this->version(1);
        self::assertSame(['pending', 'source_deleted', $this->now() + 30 * self::DAY], [$pending['state'], $pending['reason'], $pending['eligible_at']]);

        $this->at(65, '11:59:59');
        $this->cron();
        $this->assertRecoverable($content);
        $this->at(65, '12:00:00');
        $this->cron();
        $this->assertGone($content);

        // The deletion marker alone is no history; it goes the same slow way.
        $this->cron();
        self::assertSame([3], $this->inState('pending'));
        $this->at(95, '12:00:01');
        $this->cron();
        $this->cron();
        self::assertSame([2], array_column($this->listed(), 'commit_seq'));

        // A file nobody backs up any more, with no deletion recorded, stays as it is.
        $this->at(400);
        $this->cron();
        self::assertSame([2], $this->inState('retained'));
        $this->assertRecoverable($untouched);
        $this->assertConsistent(settled: true);
    }

    public function testD18AJumpOfTheClockStopsRemovalUntilTheAdministratorHasLooked(): void
    {
        $this->cronRanAllAlong = false;
        $version = $this->change(random_bytes(16));
        $other = $this->change(random_bytes(16));
        $this->scheduleRemoval($version[1]);
        $this->scheduleRemoval($other[1]);
        $this->cron();
        self::assertFalse($this->lifecycle()['removal_suspended']);

        // The host comes back with its clock two months ahead.
        $this->clock->advanceSeconds(60 * self::DAY);
        for ($run = 0; $run < 3; $run++) {
            $done = $this->cron();
            self::assertArrayNotHasKey('versions_purging', $done);
        }
        self::assertTrue($this->lifecycle()['removal_suspended']);
        self::assertSame(0, $this->storage()->collector->run()['versions_purging'] ?? 0);
        $this->assertRecoverable($version);
        // What the owner can do does not wait for the administrator.
        self::assertSame('held', $this->recall($other[1])->body['state']);

        // The administrator checks the date and says it is right: two
        // months did pass, and what was due is removed.
        $guard = $this->storage()->clockGuard;
        self::assertStringContainsString('2026-01-01T00:00:00Z to 2026-03-02T00:00:00Z', (string) $guard->suspended());
        $guard->accept();
        self::assertSame(1, $this->cron()['versions_purging']);
        $this->assertGone($version);
        $this->assertRecoverable($other);

        // An outage of more than a day looks the same to the server and is treated the same.
        $third = $this->change(random_bytes(16));
        $this->scheduleRemoval($third[1]);
        $this->clock->advanceSeconds(30 * self::DAY);
        self::assertFalse($this->lifecycle()['removal_suspended']);
        self::assertArrayNotHasKey('versions_purging', $this->cron());
        self::assertTrue($this->lifecycle()['removal_suspended']);
        $this->assertRecoverable($third);
        $this->storage()->clockGuard->accept();
        $this->cron();
        $this->assertGone($third);
    }

    public function testADeadlineWrittenWhileTheClockIsBehindStillLastsTheWholeDelay(): void
    {
        $this->cronRanAllAlong = false;
        $version = $this->change(random_bytes(16));
        $this->at(50);
        $this->cron();
        $lastSeen = $this->now();

        // The host comes back with its clock forty days behind.
        $this->at(10);
        $this->cron();
        $answer = $this->scheduleRemoval($version[1]);
        self::assertSame($lastSeen + 30 * self::DAY, $answer->body['eligible_at']);
        self::assertSame($lastSeen + 30 * self::DAY, $this->scheduleClosure($this->owner)->body['eligible_at']);
        self::assertSame(200, $this->cancelClosure($this->owner)->status);

        // Set right again, nothing is due: the deadline did not start in the past.
        $this->at(50, '00:10:00');
        for ($run = 0; $run < 3; $run++) {
            self::assertSame(0, ($this->cron()['versions_purging'] ?? 0));
        }
        self::assertFalse($this->lifecycle()['removal_suspended']);
        self::assertSame('pending', $this->version(1)['state']);
        $this->assertRecoverable($version);
    }

    public function testD18EveryChangeLeavesALineTheClientCanReadLater(): void
    {
        $version = $this->change(random_bytes(16));
        $deadline = $this->scheduleRemoval($version[1])->body['eligible_at'];
        $this->recall($version[1]);
        $this->releaseHold($version[1]);
        $closure = $this->scheduleClosure($this->owner);
        self::assertSame(200, $closure->status, json_encode($closure->body));
        $this->cancelClosure($this->owner);

        $events = $this->events();
        self::assertSame(
            ['removal_requested', 'version_recalled', 'hold_released', 'closure_scheduled', 'closure_cancelled'],
            array_column($events, 'kind'),
        );
        self::assertSame([$version[1]['ref']->hex(), 'requested', $deadline, $this->now()], [
            $events[0]['version_id'], $events[0]['reason'], $events[0]['eligible_at'], $events[0]['created_at'],
        ]);
        self::assertSame($closure->body['eligible_at'], $events[3]['eligible_at']);

        // The list is read in pages from where the client stopped.
        $path = "/api/v1/accounts/{$this->accountId()}/events";
        $page = $this->get($path, ['after' => (string) $events[1]['event_id'], 'limit' => '2'], $this->readToken())->body;
        self::assertSame([['hold_released', 'closure_scheduled'], true], [array_column($page['events'], 'kind'), $page['more']]);
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->get($path));
    }
}
