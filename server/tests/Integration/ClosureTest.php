<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Storage\Usage;
use Bakkit\Server\Tests\Support\TestClient;

/**
 * D10 to D13 and D17, and the quarantine half of D16: closing an account
 * and resetting a claim are the two acts that end a whole repository, and
 * neither removes a byte before the delay is over.
 */
final class ClosureTest extends LifecycleTestCase
{
    private const VERSION_CHARGE = 600 + 200 + 2 * Usage::OBJECT_OVERHEAD_BYTES;

    /**
     * A history with every kind of version in it.
     *
     * @return array{retained: list<array<string, mixed>>, pending: list<array<string, mixed>>, held: list<array<string, mixed>>}
     */
    private function mixedHistory(): array
    {
        $retained = $this->change(random_bytes(16));
        $pending = $this->change(random_bytes(16));
        $held = $this->change(random_bytes(16));
        self::assertSame(200, $this->scheduleRemoval($pending[1])->status);
        self::assertSame(200, $this->scheduleRemoval($held[1])->status);
        self::assertSame('held', $this->recall($held[1])->body['state']);
        return ['retained' => $retained, 'pending' => $pending, 'held' => $held];
    }

    public function testD10AScheduledClosureStopsBackupsAndFreezesEverythingThatExists(): void
    {
        $history = $this->mixedHistory();
        $account = $this->accountId();
        $this->at(10, '12:00:00');
        // An upload in progress, with a reservation and a staged object.
        $deviceToken = $this->backupToken($this->owner);
        $uploadId = random_bytes(16);
        $unfinished = [self::chunk(600), self::chunk(600)];
        self::assertSame(200, $this->plan($deviceToken, $uploadId, $unfinished)->status);
        self::assertSame(200, $this->put($deviceToken, $uploadId, $unfinished[0])->status);

        $scheduled = $this->scheduleClosure($this->owner);
        self::assertSame(200, $scheduled->status, json_encode($scheduled->body));
        $deadline = $this->now() + 30 * self::DAY;
        self::assertSame(['closure_pending', 1, $deadline], [$scheduled->body['state'], $scheduled->body['closure_generation'], $scheduled->body['eligible_at']]);
        self::assertSame('closure_pending', $this->lookup()['state']);

        // No new commit, also not with the token from before; what was not committed is given up.
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->put($deviceToken, $uploadId, $unfinished[1]));
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->commit($this->owner, $deviceToken, $uploadId, [self::tombstone(random_bytes(16))]));
        $status = $this->lifecycle();
        self::assertSame(0, $status['bytes']['reserved_bytes']);
        self::assertSame(['generation' => 1, 'scheduled_at' => '2026-01-11 12:00:00.000000', 'eligible_at' => $deadline], $status['closure']);
        self::assertSame(['retained' => 1, 'pending' => 1, 'held' => 1, 'purging' => 0, 'next_eligible_at' => 30 * self::DAY + $this->originTime()], $status['versions']);

        // The owner's single-version operations wait: the closure is cancelled first.
        self::assertError(409, 'ACCOUNT_STATE_FORBIDS', $this->recall($history['pending'][1]));
        self::assertError(409, 'ACCOUNT_STATE_FORBIDS', $this->scheduleRemoval($history['retained'][1]));
        self::assertError(409, 'ACCOUNT_STATE_FORBIDS', $this->releaseHold($history['held'][1]));

        // The pending version's own deadline (day 30) passes during the
        // wait. Nothing is collected while the closure is pending.
        $this->at(35);
        for ($run = 0; $run < 3; $run++) {
            $done = $this->cron();
            self::assertSame(0, $done['versions_purging'] + $done['closures_purging'] + $done['objects_released']);
        }
        $this->at(40, '11:59:59');
        $this->cron();
        self::assertSame('closure_pending', $this->lookup()['state']);
        self::assertSame(['retained', 'pending', 'held'], array_column($this->listed(), 'state'));
        foreach ($history as $objects) {
            $this->assertRecoverable($objects);
        }
        self::assertSame(bin2hex($this->owner->envelope), $this->get("/api/v1/accounts/$account/envelope")->body['envelope']);
        self::assertSame(201, $this->post("/api/v1/accounts/$account/leases", [], $this->readToken())->status, 'an export can protect itself');
        $this->assertConsistent(settled: true);
    }

    public function testD11ACancelledClosureGivesTheHistoryBackAsItWas(): void
    {
        $history = $this->mixedHistory();
        $this->at(10, '12:00:00');
        self::assertSame(200, $this->scheduleClosure($this->owner)->status);

        // One second before the closure's deadline, with nothing but the
        // keys the recovery words give: no device, no state from before.
        $this->at(40, '11:59:59');
        $this->cron();
        $cancelled = $this->cancelClosure($this->owner);
        self::assertSame(200, $cancelled->status, json_encode($cancelled->body));
        self::assertSame('active', $this->lookup()['state']);
        self::assertNull($this->lifecycle()['closure']);

        // The pending version's deadline (day 30) is ten days past. It is
        // not removed now: it starts a full delay from the cancellation.
        for ($run = 0; $run < 3; $run++) {
            self::assertSame(0, array_sum($this->cron()));
        }
        $listed = array_column($this->listed(), null, 'commit_seq');
        self::assertSame(['retained', 'pending', 'held'], array_column($listed, 'state'));
        self::assertSame($this->now() + 30 * self::DAY, $listed[2]['eligible_at']);
        foreach ($history as $objects) {
            $this->assertRecoverable($objects);
        }

        // Devices stay revoked until the owner enrolls one again.
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($this->owner, Role::Device, Scope::Backup));
        $device = $this->owner->withNewDevice();
        self::assertSame(201, $this->enroll($this->owner, $device)->status);
        $this->owner = $device;
        $after = $this->change(random_bytes(16));
        // And now single versions can be recalled.
        self::assertSame('held', $this->recall($history['pending'][1])->body['state']);

        $this->at(71);
        $this->cron();
        foreach ([...array_values($history), $after] as $objects) {
            $this->assertRecoverable($objects);
        }
        $this->assertConsistent(settled: true);
    }

    public function testD12AClosureIsScheduledOnceAndCannotBeCancelledOnceRemovalHasBegun(): void
    {
        $history = $this->mixedHistory();
        $this->at(10, '12:00:00');
        $first = $this->scheduleClosure($this->owner)->body;

        // Asking again, later, or with a deadline of one's own.
        $this->at(20);
        self::assertError(409, 'ACCOUNT_STATE_FORBIDS', $this->scheduleClosure($this->owner));
        $forged = $this->operate(
            $this->owner,
            \Bakkit\Server\Auth\Operation::ScheduleClosure,
            'closure/schedule',
            pack('N', 30),
            ['deletion_protection_days' => 30, 'eligible_at' => $this->now(), 'closure_generation' => 7],
        );
        self::assertContains($forged->status, [400, 409]);
        self::assertSame(['generation' => 1, 'eligible_at' => $first['eligible_at']], array_intersect_key($this->lifecycle()['closure'], ['generation' => 0, 'eligible_at' => 0]));

        // The deadline arrives and cron takes the step that is not taken back.
        $this->at(40, '12:00:00');
        $done = $this->storage()->collector->beginClosurePurges();
        self::assertSame(1, $done);
        self::assertSame('purging', $this->lookup()['state']);
        self::assertError(409, 'TOO_LATE', $this->cancelClosure($this->owner));
        self::assertSame('purging', $this->lookup()['state']);
        // Nothing is promised to be readable from here on.
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($this->owner, Role::Read, Scope::Read));
        unset($history);
    }

    public function testD12TheDaysTheOwnerSignsMustBeTheServers(): void
    {
        $this->mixedHistory();
        foreach ([0, 14, 29, 31] as $days) {
            self::assertError(409, 'POLICY_MISMATCH', $this->scheduleClosure($this->owner, $days));
        }
        self::assertSame('active', $this->lookup()['state']);
    }

    public function testD13ACommitBeforeTheClosureIsProtectedAndOneAfterItIsRefused(): void
    {
        $shared = self::chunk(600);
        $before = $this->change(random_bytes(16), $shared);
        // A second upload reuses the committed chunk and stages a new one.
        $token = $this->backupToken($this->owner);
        $uploadId = random_bytes(16);
        $fresh = self::chunk(600);
        $manifest = self::object(\Bakkit\Server\Storage\ObjectRef::MANIFEST, 200, [$shared, $fresh]);
        $this->upload($token, $uploadId, [$shared, $fresh, $manifest]);
        self::assertNotSame([], $this->files('objects'));

        self::assertSame(200, $this->scheduleClosure($this->owner)->status);
        // Ordered after the closure: refused, and its upload is gone.
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->commit($this->owner, $token, $uploadId, [self::contentVersion($manifest)]));
        self::assertSame(['aborted'], $this->pdo->query('SELECT state FROM uploads WHERE first_commit_seq IS NULL')->fetchAll(\PDO::FETCH_COLUMN));
        self::assertSame([], $this->files('staging'));
        self::assertCount(1, $this->listed());

        // What the aborted upload stored and never committed goes the way
        // of any orphan. The committed chunk it shared does not.
        $this->clock->advanceSeconds(2 * self::DAY);
        $this->cron();
        $this->assertGone([$fresh, $manifest]);
        $this->assertRecoverable($before);
        $this->clock->advanceSeconds(27 * self::DAY);
        $this->cron();
        $this->assertRecoverable($before);
        $this->assertConsistent(settled: true);
    }

    public function testD17AfterTheDelayTheAccountIsRemovedAndLeavesOnlyItsMarker(): void
    {
        $history = $this->mixedHistory();
        $account = $this->accountId();
        $repository = $this->owner->repositoryId;
        $this->at(10, '12:00:00');
        self::assertSame(200, $this->scheduleClosure($this->owner)->status);

        $this->at(40, '11:59:59');
        $this->cron();
        foreach ($history as $objects) {
            $this->assertRecoverable($objects);
        }
        // A read in progress holds the purge back, for as long as a lease lasts.
        $lease = $this->post("/api/v1/accounts/$account/leases", [], $this->readToken())->body;
        $this->at(40, '12:00:00');
        self::assertSame(0, $this->cron()['closures_purging']);
        self::assertSame('closure_pending', $this->lookup()['state']);
        self::assertSame(200, $this->post("/api/v1/accounts/$account/leases/{$lease['lease_id']}/release", [], $this->readToken())->status);

        // Small batches, and a second worker running the same code in between.
        $storage = $this->storage();
        self::assertSame(1, $storage->collector->beginClosurePurges());
        self::assertSame(0, $this->storage()->collector->beginClosurePurges());
        $purged = 0;
        for ($run = 0; $run < 20 && $this->lookup()['state'] !== 'closed'; $run++) {
            $purged += $storage->collector->purgeRepositories(2);
            $purged += $this->storage()->collector->purgeRepositories(2);
            $this->assertConsistent();
        }
        self::assertSame(6, $purged);

        // Bytes and capacity.
        self::assertSame([], $this->files('objects'));
        self::assertDirectoryDoesNotExist($this->storageDir . '/objects/' . bin2hex($repository));
        self::assertSame(['stored' => 0, 'reserved' => 0], $storage->usage->of((string) hex2bin($account)));
        self::assertSame(['stored' => 0, 'reserved' => 0], $storage->usage->ofServer());
        // Secrets and catalog.
        foreach (['versions', 'objects', 'object_references', 'uploads', 'upload_objects', 'account_keys', 'sessions', 'challenges', 'read_leases'] as $table) {
            self::assertSame(0, $this->rowCount($table), $table);
        }
        self::assertSame(
            [['purged', '']],
            $this->pdo->query('SELECT state, envelope FROM repositories')->fetchAll(\PDO::FETCH_NUM),
            'the repository ID stays taken and the envelope is gone',
        );
        self::assertError(404, 'ENVELOPE_NOT_FOUND', $this->get("/api/v1/accounts/$account/envelope"));
        self::assertSame(['account_closed'], array_map(
            static fn (int $kind): string => \Bakkit\Server\Lifecycle\EventKind::from($kind)->label(),
            array_map(intval(...), $this->pdo->query('SELECT kind FROM lifecycle_events')->fetchAll(\PDO::FETCH_COLUMN)),
        ));

        // The marker: the alias exists, is closed and is nobody's to claim.
        self::assertSame(['account_id' => $account, 'epoch' => 1, 'state' => 'closed', 'repository_id' => null], $this->lookup());
        self::assertError(409, 'ACCOUNT_ALREADY_CLAIMED', $this->claim(new TestClient()));
        self::assertError(409, 'ACCOUNT_ALREADY_CLAIMED', $this->claim($this->owner), 'the old claim is not replayed');
        self::assertSame(0, array_sum($this->cron()));

        // Only the administrator opens it again, under a new epoch.
        self::assertNull($this->services()->claimReset->reset('owner'));
        self::assertSame(['unclaimed', 2], [$this->lookup()['state'], $this->lookup()['epoch']]);
        self::assertSame(0, $this->rowCount('lifecycle_events'), 'the next owner is not told of the last one\'s closure');
        $next = $this->claimed();
        self::assertNotSame($repository, $next->repositoryId);
        $this->assertConsistent(settled: true);
    }

    public function testAClaimResetDoesNotStopAPurgeThatHasBegun(): void
    {
        $this->mixedHistory();
        $repository = $this->owner->repositoryId;
        $this->at(10, '12:00:00');
        self::assertSame(200, $this->scheduleClosure($this->owner)->status);
        $this->at(40, '12:00:00');
        $collector = $this->storage()->collector;
        self::assertSame(1, $collector->beginClosurePurges());
        self::assertSame(2, $collector->purgeRepositories(2));
        self::assertSame('purging', $this->lookup()['state']);

        // The administrator frees the alias while the removal is under way.
        self::assertSame($repository, $this->services()->claimReset->reset('owner'));
        self::assertSame(['unclaimed', 2], [$this->lookup()['state'], $this->lookup()['epoch']]);
        self::assertSame(
            ['purging', null],
            $this->pdo->query('SELECT state, purge_eligible_at FROM repositories')->fetch(\PDO::FETCH_NUM),
            'the old repository got no new delay',
        );

        $next = $this->claimed();
        $this->cron();
        $this->cron();
        self::assertSame(
            ['purged', 'active'],
            $this->pdo->query('SELECT state FROM repositories ORDER BY created_at, state DESC')->fetchAll(\PDO::FETCH_COLUMN),
        );
        self::assertDirectoryDoesNotExist($this->storageDir . '/objects/' . bin2hex($repository));
        self::assertSame('active', $this->lookup()['state']);
        self::assertNotSame($repository, $next->repositoryId);
        $this->assertConsistent(settled: true);
    }

    /** A version scheduled under a longer delay than the closure's keeps its deadline. */
    public function testD17TheAccountOutlivesItsClosureDeadlineWhileALaterDeadlineStands(): void
    {
        $version = $this->change(random_bytes(16));
        $versionDeadline = $this->scheduleRemoval($version[1])->body['eligible_at'];
        $this->configure(['deletion_protection_days' => 14]);
        $this->at(1);
        $closure = $this->scheduleClosure($this->owner, 14)->body;
        self::assertSame($this->now() + 14 * self::DAY, $closure['eligible_at']);
        self::assertGreaterThan($closure['eligible_at'], $versionDeadline);

        $this->at(15, '00:00:01');
        self::assertSame(0, $this->cron()['closures_purging']);
        $this->assertRecoverable($version);
        $this->at(29, '23:59:59');
        self::assertSame(0, $this->cron()['closures_purging']);
        $this->assertRecoverable($version);
        $this->at(30);
        self::assertSame(1, $this->cron()['closures_purging']);
    }

    public function testD16AClaimResetPutsTheOldRepositoryInQuarantineForTheWholeDelay(): void
    {
        $old = $this->owner;
        $history = $this->mixedHistory();
        $oldBytes = 3 * self::VERSION_CHARGE;
        $this->at(5, '12:00:00');
        self::assertSame($old->repositoryId, $this->services()->claimReset->reset('owner'));
        $deadline = $this->now() + 30 * self::DAY;
        self::assertSame(
            ['retired', 30, $deadline],
            $this->pdo->query('SELECT state, purge_delay_days, purge_eligible_at FROM repositories')->fetch(\PDO::FETCH_NUM),
        );

        // The next owner sees nothing of it, and it is all still there.
        $this->owner = $this->claimed();
        $new = $this->change(random_bytes(16));
        self::assertSame([1], array_column($this->listed(), 'commit_seq'));
        $bytes = $this->lifecycle()['bytes'];
        self::assertSame([self::VERSION_CHARGE, $oldBytes, self::VERSION_CHARGE + $oldBytes], [$bytes['retained_bytes'], $bytes['other_bytes'], $bytes['stored_bytes']]);
        self::assertSame([], $this->events(), 'the quarantine is the old repository\'s business');

        $store = $this->storage()->store;
        $oldFiles = static fn (): array => array_map(
            static fn (array $object): bool => is_file($store->objectPath($old->repositoryId, $object['ref'])),
            array_merge(...array_values($history)),
        );
        $this->at(35, '11:59:59');
        for ($run = 0; $run < 3; $run++) {
            $this->cron();
        }
        self::assertSame(array_fill(0, 6, true), $oldFiles());
        // Its envelope is kept as long as the data it opens.
        self::assertSame(bin2hex($old->envelope), bin2hex((string) $this->pdo->query("SELECT envelope FROM repositories WHERE state = 'retired'")->fetchColumn()));

        $this->at(35, '12:00:00');
        $done = $this->cron();
        self::assertSame([1, 6], [$done['quarantines_purging'], $done['objects_purged']]);
        $this->cron();
        self::assertSame(array_fill(0, 6, false), $oldFiles());
        self::assertSame(
            [['active', bin2hex($this->owner->envelope)], ['purged', '']],
            array_map(
                static fn (array $row): array => [$row[0], bin2hex((string) $row[1])],
                $this->pdo->query('SELECT state, envelope FROM repositories ORDER BY created_at DESC, state')->fetchAll(\PDO::FETCH_NUM),
            ),
        );
        // The account and the new owner's data are untouched.
        self::assertSame('active', $this->lookup()['state']);
        $this->assertRecoverable($new);
        self::assertSame(self::VERSION_CHARGE, $this->lifecycle()['bytes']['stored_bytes']);
        $this->assertConsistent(settled: true);
    }

    private function originTime(): int
    {
        return (new \DateTimeImmutable('2026-01-01T00:00:00Z'))->getTimestamp();
    }
}
