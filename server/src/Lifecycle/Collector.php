<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Account\Accounts;
use Bakkit\Server\Account\AccountState;
use Bakkit\Server\Account\Challenges;
use Bakkit\Server\Account\Keys;
use Bakkit\Server\Account\ListedHandles;
use Bakkit\Server\Account\Repositories;
use Bakkit\Server\Account\Sessions;
use Bakkit\Server\Clock;
use Bakkit\Server\Storage\ObjectPurge;
use Bakkit\Server\Storage\ObjectStore;
use Bakkit\Server\Storage\Uploads;
use Bakkit\Server\Storage\Usage;
use PDO;

/**
 * The only code that makes committed data unrecoverable (ADR 0010,
 * sections 4, 6 and 7). Cron runs it in bounded batches.
 *
 * Every step that cannot be undone is decided under the account's lock,
 * where the deadline, the state, the generation and the leases are
 * looked at once more: a recall, a cancelled closure or a lease that came
 * first wins, and after the step none of them can. What a run leaves
 * unfinished is in a state that says so (`purging`), and the next run or a
 * second worker continues from the rows, not from memory.
 *
 * Nothing here runs while the clock guard has stopped removal, and nothing
 * of an account the configuration does not list begins to be removed: only
 * what was `purging` already is finished.
 */
final class Collector
{
    /**
     * @param ?\Closure(string): void $step called with the name of each
     *        irreversible step, inside its transaction; tests stop there
     *        to stand in for a crash
     */
    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly int $protectionDays,
        private readonly Accounts $accounts,
        private readonly ListedHandles $listed,
        private readonly Repositories $repositories,
        private readonly Keys $keys,
        private readonly Sessions $sessions,
        private readonly Challenges $challenges,
        private readonly VersionLifecycle $versions,
        private readonly Leases $leases,
        private readonly Events $events,
        private readonly ClockGuard $guard,
        private readonly ObjectPurge $purge,
        private readonly ObjectStore $store,
        private readonly Uploads $uploads,
        private readonly Usage $usage,
        private readonly ?\Closure $step = null,
    ) {
    }

    /** @return array<string, int> what one run did, for the cron log and tests */
    public function run(int $batch = 200): array
    {
        if ($this->guard->suspended() !== null) {
            return ['suspended' => 1];
        }
        return [
            'versions_purging' => $this->beginVersionPurges($batch),
            'objects_released' => $this->releaseObjects($batch),
            'versions_collected' => $this->forgetPurgedVersions($batch),
            'closures_purging' => $this->beginClosurePurges(),
            'quarantines_purging' => $this->beginQuarantinePurges(),
            'objects_purged' => $this->purgeRepositories($batch),
        ];
    }

    /** Pending versions past their deadline, of active accounts only: a pending closure freezes everything. */
    public function beginVersionPurges(int $limit): int
    {
        // The same two conditions as VersionLifecycle::due, so that accounts
        // whose versions wait for a delay that was raised since do not fill
        // the batch run after run.
        $due = $this->pdo->prepare(
            "SELECT DISTINCT a.account_id FROM versions v JOIN accounts a ON a.repository_id = v.repository_id
              WHERE v.state = 'pending' AND v.eligible_at <= ? AND v.requested_at + ? <= ? AND a.state = 'active'
                AND {$this->listed->condition('a.handle')}
              ORDER BY a.account_id LIMIT 100"
        );
        $due->execute([$this->now(), $this->protectionDays * 86400, $this->now()]);
        $begun = 0;
        foreach ($due->fetchAll(PDO::FETCH_COLUMN) as $accountId) {
            $begun += $this->transaction(function () use ($accountId, $limit): int {
                $account = $this->accounts->lock((string) $accountId);
                if ($account === null || $account->state !== AccountState::Active || $account->repositoryId === null) {
                    return 0;
                }
                $repositoryId = $account->repositoryId;
                if ($this->guard->suspended() !== null || $this->leases->protects($repositoryId)) {
                    return 0;
                }
                $manifests = [];
                $count = 0;
                foreach ($this->versions->due($repositoryId, $limit) as $version) {
                    if ($this->versions->beginPurge($repositoryId, $version['commit_seq'])) {
                        $count++;
                        if ($version['manifest_id'] !== null) {
                            $manifests[] = $version['manifest_id'];
                        }
                    }
                }
                if ($count > 0) {
                    $this->purge->releaseManifests($repositoryId, $manifests);
                    $this->events->record($account->accountId, $repositoryId, EventKind::VersionsCollected, versionCount: $count);
                    $this->step('versions-purging');
                }
                return $count;
            });
        }
        return $begun;
    }

    /**
     * Objects a collection has marked: those nothing refers to any more
     * are removed, and removing one marks what it referred to. Three passes
     * take a manifest, its chunk lists and their chunks in one run.
     */
    public function releaseObjects(int $limit): int
    {
        $released = 0;
        $budget = $limit;
        for ($pass = 0; $pass < 3 && $budget > 0; $pass++) {
            $rows = $this->purge->releaseCandidates($budget);
            $budget -= count($rows);
            $before = $released;
            foreach ($rows as $row) {
                if ($this->purge->beginRelease($row)) {
                    $this->step('object-purging');
                    $released += $this->purge->finish($row);
                }
            }
            if ($released === $before) {
                break;
            }
        }
        return $released;
    }

    /** The rows of collected versions, once their manifests are gone. */
    public function forgetPurgedVersions(int $limit): int
    {
        $forgotten = 0;
        foreach ($this->versions->repositoriesWithPurging(100) as $repository) {
            if ($forgotten >= $limit) {
                break;
            }
            $forgotten += $this->transaction(function () use ($repository, $limit, $forgotten): int {
                $this->accounts->lock((string) $repository['account_id']);
                return $this->versions->forgetPurged((string) $repository['repository_id'], $limit - $forgotten);
            });
        }
        return $forgotten;
    }

    /** Accounts whose closure delay is over. */
    public function beginClosurePurges(): int
    {
        $begun = 0;
        foreach ($this->accounts->closuresDue($this->protectionDays, 20) as $accountId) {
            $begun += $this->transaction(function () use ($accountId): int {
                $account = $this->accounts->lock($accountId);
                if (
                    $account === null
                    || $account->state !== AccountState::ClosurePending
                    || $account->repositoryId === null
                    || !in_array($accountId, $this->accounts->closuresDue($this->protectionDays, PHP_INT_MAX), true)
                ) {
                    return 0;
                }
                $repositoryId = $account->repositoryId;
                // A version scheduled under a longer delay than the closure's keeps its own deadline.
                $lastDeadline = $this->versions->lastDeadline($repositoryId);
                if (
                    $this->guard->suspended() !== null
                    || $this->leases->protects($repositoryId)
                    || ($lastDeadline !== null && $lastDeadline > $this->now())
                ) {
                    return 0;
                }
                $this->accounts->beginPurge($account);
                $this->repositories->beginPurge($repositoryId, 'active');
                $this->versions->beginPurgeOfRepository($repositoryId);
                $this->sessions->deleteForAccount($accountId);
                $this->leases->deleteForRepository($repositoryId);
                $this->events->record($accountId, $repositoryId, EventKind::PurgeStarted);
                $this->step('closure-purging');
                return 1;
            });
        }
        return $begun;
    }

    /** Repositories retired by a claim reset whose quarantine is over. */
    public function beginQuarantinePurges(): int
    {
        if ($this->guard->suspended() !== null) {
            return 0;
        }
        $begun = 0;
        foreach ($this->repositories->quarantinesDue($this->protectionDays, 20) as $due) {
            $begun += $this->transaction(function () use ($due): int {
                $this->accounts->lock((string) $due['account_id']);
                $stillDue = array_column($this->repositories->quarantinesDue($this->protectionDays, PHP_INT_MAX), 'repository_id');
                if (!in_array($due['repository_id'], $stillDue, true) || !$this->repositories->beginPurge((string) $due['repository_id'], 'retired')) {
                    return 0;
                }
                $this->versions->beginPurgeOfRepository((string) $due['repository_id']);
                $this->events->record((string) $due['account_id'], (string) $due['repository_id'], EventKind::PurgeStarted);
                $this->step('quarantine-purging');
                return 1;
            });
        }
        return $begun;
    }

    /**
     * Removes the objects of repositories that are purged as a whole, and
     * what is left of a repository once its last object is gone.
     */
    public function purgeRepositories(int $limit): int
    {
        $purged = 0;
        foreach ($this->repositories->purging(10) as $repository) {
            $repositoryId = (string) $repository['repository_id'];
            $rows = $limit - $purged > 0 ? $this->purge->ofRepository($repositoryId, $limit - $purged) : [];
            foreach ($rows as $row) {
                $purged += $this->purge->remove($row);
                $this->step('repository-object-removed');
            }
            if ($rows === [] && $limit - $purged > 0) {
                $this->finishRepository((string) $repository['account_id'], $repositoryId);
            }
        }
        return $purged;
    }

    private function finishRepository(string $accountId, string $repositoryId): void
    {
        $this->transaction(function () use ($accountId, $repositoryId): void {
            $account = $this->accounts->lock($accountId);
            $this->usage->lock($accountId);
            if ($account === null || $this->purge->ofRepository($repositoryId, 1) !== []) {
                return;
            }
            $this->uploads->forgetRepository($accountId, $repositoryId);
            $this->versions->forgetRepository($repositoryId);
            $this->leases->deleteForRepository($repositoryId);
            $this->keys->deleteForRepository($repositoryId);
            $this->repositories->finishPurge($repositoryId);
            $this->store->removeRepository($repositoryId);
            // What stays of it is the one line that says it was purged.
            $this->events->deleteForRepository($repositoryId);
            $this->events->record($accountId, $repositoryId, EventKind::RepositoryPurged);
            $this->step('repository-purged');
            // A quarantined repository of an earlier owner ends here. The
            // account's own repository takes the account with it.
            if ($account->state === AccountState::Purging && $account->repositoryId === $repositoryId) {
                $this->sessions->deleteForAccount($accountId);
                $this->challenges->deleteForAccount($accountId);
                $this->accounts->close($account);
                $this->events->deleteForClosedAccount($accountId);
                $this->events->record($accountId, null, EventKind::AccountClosed);
                $this->step('account-closed');
            }
        });
    }

    private function now(): int
    {
        return $this->clock->now()->getTimestamp();
    }

    private function step(string $name): void
    {
        if ($this->step !== null) {
            ($this->step)($name);
        }
    }

    /**
     * @template T
     * @param \Closure(): T $work
     * @return T
     */
    private function transaction(\Closure $work): mixed
    {
        $this->pdo->beginTransaction();
        try {
            $result = $work();
            $this->pdo->commit();
            return $result;
        } catch (\Throwable $error) {
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }
    }
}
