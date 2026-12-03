<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\VersionRequest;
use Bakkit\Server\Tests\Support\SimulatedCrash;

/**
 * R01, R02, R04 and R07 to R12 through the server: commits over the API,
 * cron, and what is listed and readable afterwards. The sets of R01 to R06
 * are also checked on the policy alone, in RetentionPolicyTest.
 *
 * Every expected set here is the normal history. That the versions outside
 * it are still stored and readable is asserted next to it each time.
 */
final class RetentionTest extends LifecycleTestCase
{
    protected function setUp(): void
    {
        parent::setUp();
        $this->withPolicy([]);
    }

    /**
     * One version at noon of day 0, then a hundred on day 1 from 12:00 to 13:39.
     *
     * @return array<int, list<array<string, mixed>>> objects by commit number
     */
    private function burstAfterACheckpoint(string $fileId): array
    {
        $this->at(0, '12:00:00');
        $versions = [1 => $this->change($fileId)];
        $this->at(1, '12:00:00');
        for ($n = 2; $n <= 101; $n++) {
            $versions[$n] = $this->change($fileId);
            $this->clock->advanceSeconds(60);
        }
        return $versions;
    }

    public function testR01AndR02ABurstThenTheEndOfItsWindow(): void
    {
        $versions = $this->burstAfterACheckpoint(random_bytes(16));

        $this->at(1, '14:00:00');
        $this->cron();
        self::assertSame([1, ...range(92, 101)], $this->inState('retained'));
        self::assertSame(range(2, 91), $this->inState('pending'));
        $firstDeadline = $this->now() + 30 * self::DAY;
        foreach ($versions as $objects) {
            $this->assertRecoverable($objects);
        }
        self::assertSame(0, array_sum($this->cron()), 'a second run finds nothing to do');

        // R02: the window closes. Nothing new is committed, nothing is created.
        $this->at(2, '00:00:00');
        self::assertSame(9, $this->cron()['versions_scheduled']);
        self::assertSame([1, 101], $this->inState('retained'));
        self::assertCount(101, $this->listed());
        $secondDeadline = $this->now() + 30 * self::DAY;
        foreach ($this->listed() as $version) {
            $expected = match (true) {
                in_array($version['commit_seq'], [1, 101], true) => null,
                $version['commit_seq'] <= 91 => $firstDeadline,
                default => $secondDeadline,
            };
            self::assertSame($expected, $version['eligible_at'], "deadline of version {$version['commit_seq']}");
        }
        foreach ([2, 91, 92, 100] as $seq) {
            $this->assertRecoverable($versions[$seq]);
        }
        $this->assertConsistent(settled: true);
    }

    public function testR04AFileThatDoesNotChangeKeepsItsOneVersion(): void
    {
        $this->at(0, '12:00:00');
        $only = $this->change(random_bytes(16));
        $this->at(60);
        self::assertSame(0, array_sum($this->cron()));
        self::assertSame([[1, 'retained']], array_map(static fn (array $v): array => [$v['commit_seq'], $v['state']], $this->listed()));
        self::assertSame(2, $this->rowCount('objects'), 'no manifest was made for the days in between');
        $this->assertRecoverable($only);
    }

    /**
     * The commit has no field for a time, and one a client adds is not
     * read: a client whose clock is a year off gets the receive times, the
     * sets and the deadlines of one whose clock is right.
     */
    public function testR07TheClientsClockDecidesNothing(): void
    {
        $outcomes = [];
        foreach (['-1 year', '+1 year'] as $clientClock) {
            $client = $clientClock === '-1 year' ? $this->owner : $this->claimedSecondAccount();
            $alias = $clientClock === '-1 year' ? '' : 'second';
            $claimedTime = (new \DateTimeImmutable('2026-01-01T12:00:00Z'))->modify($clientClock)->format(\DATE_ATOM);
            $fileId = str_repeat("\x07", 16);
            for ($n = 0; $n < 13; $n++) {
                $this->at(3, sprintf('10:%02d:00', $n));
                $token = $this->backupToken($client, $alias);
                $manifest = self::object(ObjectRef::MANIFEST, 100, []);
                $uploadId = random_bytes(16);
                $this->upload($token, $uploadId, [$manifest], $alias);
                $account = $this->lookup($alias);
                $versions = [self::contentVersion($manifest, $fileId)];
                $message = SignedMessage::commit(
                    $this->serverId(),
                    (string) hex2bin($account['account_id']),
                    $client->repositoryId,
                    $account['epoch'],
                    $client->keyId(Role::Device),
                    $uploadId,
                    $versions,
                );
                $commit = $this->post("/api/v1/accounts/{$account['account_id']}/uploads/" . bin2hex($uploadId) . '/commit', [
                    'versions' => [[
                        'version_id' => $manifest['ref']->hex(),
                        'file_id' => bin2hex($fileId),
                        'root_id' => str_repeat('01', 16),
                        'kind' => 'content',
                        'manifest_id' => $manifest['ref']->hex(),
                        'reference_digest' => bin2hex($manifest['digest']),
                        'received_at' => $claimedTime,
                        'mtime' => $claimedTime,
                    ]],
                    'received_at' => $claimedTime,
                    'client_time' => $claimedTime,
                    'signature' => bin2hex($client->sign(Role::Device, $message)),
                ], $token);
                self::assertSame(200, $commit->status, json_encode($commit->body));
            }
            $this->at(3, '11:00:00');
            $this->cron();
            $read = $this->token($client, Role::Read, \Bakkit\Server\Auth\Scope::Read, $alias);
            $listed = $this->get("/api/v1/accounts/{$this->lookup($alias)['account_id']}/versions", [], $read)->body['versions'];
            $outcomes[$clientClock] = array_map(
                static fn (array $v): array => [$v['commit_seq'], $v['received_at'], $v['state'], $v['reason'], $v['eligible_at']],
                $listed,
            );
        }
        self::assertSame($outcomes['-1 year'], $outcomes['+1 year']);
        self::assertSame([1, '2026-01-04 10:00:00.000000', 'pending', 'retention', $this->now() + 30 * self::DAY], $outcomes['-1 year'][0]);
        self::assertSame([4, '2026-01-04 10:03:00.000000', 'retained', null, null], $outcomes['-1 year'][3]);
    }

    /**
     * A run that stops between two files has done the first and not the
     * second. The next run does the rest, and what was pending keeps the
     * deadline it had.
     */
    public function testR08ARunThatStopsHalfwayLosesNoCheckpointAndMovesNoDeadline(): void
    {
        $files = [str_repeat("\x01", 16), str_repeat("\x02", 16)];
        $this->at(0, '12:00:00');
        foreach ($files as $fileId) {
            $this->change($fileId);
            $this->change($fileId);
        }
        $this->at(1, '12:00:00');
        foreach ($files as $fileId) {
            $this->change($fileId);
        }
        // Day 0 has closed: each file's first version leaves the history.
        $this->at(1, '13:00:00');
        $reviewed = 0;
        try {
            $this->cron(function (string $step) use (&$reviewed): void {
                if ($step === 'file-reviewed' && ++$reviewed === 2) {
                    throw new SimulatedCrash($step);
                }
            });
            self::fail('the run did not stop');
        } catch (SimulatedCrash) {
        }
        // The files of one repository are reviewed in one transaction, and it was rolled back.
        self::assertSame([], $this->inState('pending'));

        $this->cron();
        self::assertSame([1, 3], $this->inState('pending'));
        $deadlines = array_column($this->listed(), 'eligible_at', 'commit_seq');
        self::assertSame($this->now() + 30 * self::DAY, $deadlines[1]);

        // Later runs, also after the next window closed, leave these deadlines alone.
        $this->at(2, '06:00:00');
        $this->cron();
        $this->at(9);
        $this->cron();
        $after = array_column($this->listed(), 'eligible_at', 'commit_seq');
        self::assertSame([$deadlines[1], $deadlines[3]], [$after[1], $after[3]]);
        // Day 0's checkpoint and the current version of each file are normal history throughout.
        self::assertSame([2, 4, 5, 6], $this->inState('retained'));
    }

    public function testAVersionTheHistoryNeedsAgainIsRetainedAtOnce(): void
    {
        $fileId = random_bytes(16);
        $this->at(0, '10:00:00');
        $first = $this->change($fileId);
        $second = $this->change($fileId);
        $this->at(1, '12:00:00');
        $this->cron();
        self::assertSame([1], $this->inState('pending'));

        // The owner asks for the removal of the version that took the first one's place.
        $this->at(2, '12:00:00');
        self::assertSame(200, $this->scheduleRemoval($second[1])->status);
        self::assertSame([1], $this->inState('retained'));
        self::assertSame([2], $this->inState('pending'));
        self::assertContains('versions_restored', array_column($this->events(), 'kind'));

        // The collector alone, past the first version's old deadline: no retention run was needed to save it.
        $this->at(31, '12:00:01');
        $this->storage()->collector->run();
        self::assertSame('retained', $this->version(1)['state']);
        $this->assertRecoverable($first);
    }

    public function testR09ContentOfADeletedFileIsPrunedIntoTheDelayNotOutOfExistence(): void
    {
        $fileId = random_bytes(16);
        $this->at(0, '12:00:00');
        $content = $this->change($fileId);
        $this->at(2, '12:00:00');
        $this->deleteFile($fileId);

        $this->at(32, '11:59:59');
        $this->cron();
        self::assertSame([1, 2], $this->inState('retained'));
        $this->at(32, '12:00:00');
        $this->cron();
        self::assertSame([[1, 'pending', 'source_deleted'], [2, 'retained', null]], array_map(
            static fn (array $v): array => [$v['commit_seq'], $v['state'], $v['reason']],
            $this->listed(),
        ));
        // Pruned is not deleted: thirty more days in which it restores.
        $this->at(62, '11:59:59');
        $this->cron();
        $this->assertRecoverable($content);
        self::assertSame('held', $this->recall($content[1])->body['state']);
        $this->at(120);
        $this->cron();
        $this->assertRecoverable($content);
    }

    public function testR10AFileWithThousandsOfChangesDoesNotTouchAnotherFilesHistory(): void
    {
        $quiet = random_bytes(16);
        $busy = random_bytes(16);
        $this->at(0, '12:00:00');
        $first = $this->change($quiet);
        $this->at(1, '12:00:00');
        $second = $this->change($quiet);

        // 10,000 versions of the other file, 250 to a commit.
        $token = $this->backupToken($this->owner);
        for ($commit = 0; $commit < 40; $commit++) {
            $this->at(1, sprintf('12:%02d:00', 10 + $commit));
            $token = $this->backupToken($this->owner);
            $manifests = [];
            for ($n = 0; $n < 250; $n++) {
                $manifests[] = self::object(ObjectRef::MANIFEST, 40, []);
            }
            $uploadId = random_bytes(16);
            $this->upload($token, $uploadId, $manifests);
            $answer = $this->commit($this->owner, $token, $uploadId, array_map(
                static fn (array $manifest): VersionRequest => self::contentVersion($manifest, $busy),
                $manifests,
            ));
            self::assertSame(200, $answer->status, json_encode($answer->body));
        }

        $this->at(1, '14:00:00');
        $done = $this->cron();
        self::assertSame(9990, $done['versions_scheduled']);
        $quietVersions = array_values(array_filter($this->listedInPages(), static fn (array $v): bool => $v['file_id'] === bin2hex($quiet)));
        self::assertSame(['retained', 'retained'], array_column($quietVersions, 'state'));
        $this->assertRecoverable($first);
        $this->assertRecoverable($second);

        // The quiet file is pruned by its own days and nothing else.
        $this->at(2, '00:00:00');
        $this->cron();
        $states = array_count_values(array_column($this->listedInPages(), 'state'));
        self::assertSame(['retained' => 3, 'pending' => 9999], $states);
        $this->assertRecoverable($first);
        $this->assertRecoverable($second);
    }

    public function testR11NoRequestRemovesAVersionAtOnceOrChangesThePolicy(): void
    {
        $fileId = random_bytes(16);
        $this->at(0, '12:00:00');
        $checkpoint = $this->change($fileId);
        $this->at(1, '12:00:00');
        $this->change($fileId);
        $this->cron();
        self::assertSame([1, 2], $this->inState('retained'));

        // The most a client can ask for: the start of the server's delay, with the server's numbers.
        $answer = $this->operate(
            $this->owner,
            \Bakkit\Server\Auth\Operation::ScheduleRemoval,
            'versions/' . $checkpoint[1]['ref']->hex() . '/removal',
            $checkpoint[1]['ref']->id,
            ['immediate' => true, 'deletion_protection_days' => 0, 'versions_per_window' => 1, 'horizon_days' => 0],
        );
        self::assertContains($answer->status, [200, 400]);
        $this->cron();
        $this->assertRecoverable($checkpoint);
        $status = $this->lifecycle();
        self::assertSame(
            ['deletion_protection_days' => 30, 'retention' => ['enabled' => true, 'versions_per_window' => 10, 'window_seconds' => 86400, 'horizon_days' => 30]],
            $status['policy'],
        );
        if ($answer->status === 200) {
            self::assertSame($this->now() + 30 * self::DAY, $this->version(1)['eligible_at']);
        }

        // There is no route that deletes: every route that changes anything is one of these.
        $account = '/api/v1/accounts/{account_id}';
        $changing = array_values(array_filter(array_map(
            static fn (\Bakkit\Server\Http\Route $route): ?string => $route->method === 'POST' ? substr($route->pattern, strlen($account)) : null,
            (new \Bakkit\Server\App($this->config, $this->clock, self::serverDir()))->routes(),
        )));
        self::assertSame([
            '/claim', '/challenges', '/sessions', '/devices', '/devices/{key_id}/revoke', '/closure/schedule', '/closure/cancel',
            '/uploads/{upload_id}/plan', '/uploads/{upload_id}/objects/{type}/{object_id}', '/uploads/{upload_id}/commit',
            '/uploads/{upload_id}/abort', '/versions/{version_id}/removal', '/versions/{version_id}/recall',
            '/versions/{version_id}/release', '/leases', '/leases/{lease_id}/renew', '/leases/{lease_id}/release',
        ], $changing);
        // A device, which is what gets stolen, cannot even ask for the delay to start.
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($this->owner, Role::Device, null));
    }

    public function testR12VersionsReceivedAtTheSameInstantAreOrderedByCommitNumberAfterARestartToo(): void
    {
        $fileId = random_bytes(16);
        $this->at(1, '12:00:00');
        for ($n = 1; $n <= 12; $n++) {
            $this->change($fileId);
        }
        self::assertCount(1, array_unique(array_column($this->listed(), 'received_at')));

        $this->at(1, '13:00:00');
        $this->cron();
        self::assertSame([1, 2], $this->inState('pending'));
        // The scan keeps a cursor in the database and nothing in memory:
        // each `cron()` builds its services anew, as a new process does.
        $this->at(2);
        $this->cron();
        self::assertSame([12], $this->inState('retained'));
        $this->cron();
        self::assertSame([12], $this->inState('retained'));
    }

    /** @return list<array<string, mixed>> */
    private function listedInPages(): array
    {
        $token = $this->readToken();
        $versions = [];
        do {
            $page = $this->get(
                "/api/v1/accounts/{$this->accountId()}/versions",
                ['after' => (string) ($versions === [] ? 0 : $versions[count($versions) - 1]['commit_seq'])],
                $token,
            )->body;
            array_push($versions, ...$page['versions']);
        } while ($page['more']);
        return $versions;
    }

    private function claimedSecondAccount(): \Bakkit\Server\Tests\Support\TestClient
    {
        $this->withPolicy(['accounts' => [
            ['handle' => 'owner', 'alias' => ''],
            ['handle' => 'second', 'alias' => 'second'],
        ]]);
        $this->services()->sync->apply();
        // Claimed at the same instant as the first, so that both count their windows from the same origin.
        $this->at(0, '00:00:00');
        return $this->claimed('second');
    }
}
