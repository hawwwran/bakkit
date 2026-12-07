<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Api;

use Bakkit\Server\Account\AccountState;
use Bakkit\Server\Account\Repositories;
use Bakkit\Server\Account\Session;
use Bakkit\Server\ApiError;
use Bakkit\Server\Clock;
use Bakkit\Server\Http\Input;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Response;
use Bakkit\Server\Lifecycle\AccountClosure;
use Bakkit\Server\Lifecycle\ClockGuard;
use Bakkit\Server\Lifecycle\EventKind;
use Bakkit\Server\Lifecycle\Events;
use Bakkit\Server\Lifecycle\Footprint;
use Bakkit\Server\Lifecycle\Leases;
use Bakkit\Server\Lifecycle\Reason;
use Bakkit\Server\Lifecycle\RetentionPolicy;
use Bakkit\Server\Lifecycle\VersionLifecycle;
use Bakkit\Server\Lifecycle\VersionOperations;
use Bakkit\Server\Storage\Usage;

/**
 * The routes of ADR 0010: what is on its way out and when, the owner's
 * operations on versions and on the account's closure, read leases and the
 * event list.
 */
final class LifecycleApi
{
    /** @param array<string, int> $quotaBytes by account handle */
    public function __construct(
        private readonly Clock $clock,
        private readonly int $protectionDays,
        private readonly bool $retentionEnabled,
        private readonly array $quotaBytes,
        private readonly VersionLifecycle $versions,
        private readonly VersionOperations $operations,
        private readonly AccountClosure $closure,
        private readonly Leases $leases,
        private readonly Events $events,
        private readonly Footprint $footprint,
        private readonly Usage $usage,
        private readonly ClockGuard $clockGuard,
        private readonly Repositories $repositories,
    ) {
    }

    public function status(Session $session): Response
    {
        $account = $session->account;
        $repositoryId = (string) $account->repositoryId;
        $usage = $this->usage->of($account->accountId);
        return new Response(200, [
            'account_state' => $account->state->value,
            'generation' => $account->generation,
            // Deadlines are the server's; a client counts down from this and not from its own clock.
            'server_time' => $this->clock->now()->getTimestamp(),
            'policy' => [
                'deletion_protection_days' => $this->protectionDays,
                'retention' => [
                    'enabled' => $this->retentionEnabled,
                    'versions_per_window' => RetentionPolicy::VERSIONS_PER_WINDOW,
                    'window_seconds' => RetentionPolicy::WINDOW_SECONDS,
                    'horizon_days' => RetentionPolicy::HORIZON_DAYS,
                ],
            ],
            'closure' => $account->state !== AccountState::ClosurePending ? null : [
                'generation' => $account->closureGeneration,
                'scheduled_at' => $account->closureScheduledAt,
                'eligible_at' => $account->closureEligibleAt,
            ],
            'versions' => $this->versions->summary($repositoryId),
            'bytes' => $this->footprint->of($account->accountId, $repositoryId) + [
                'stored_bytes' => $usage['stored'],
                'reserved_bytes' => $usage['reserved'],
                'quota_bytes' => $this->quotaBytes[$account->handle] ?? 0,
            ],
            'removal_suspended' => $this->clockGuard->suspended() !== null,
            // How far the record goes: a device that has seen further knows the server went back.
            'last_commit_seq' => $this->repositories->lastCommitNumber($repositoryId),
            'last_event_id' => $this->events->lastId($account->accountId, $account->repositoryId),
        ]);
    }

    public function events(Session $session, Request $request): Response
    {
        $after = Input::queryInt($request, 'after', 0, PHP_INT_MAX, 0);
        $limit = Input::queryInt($request, 'limit', 0, Events::MAX_PAGE, Events::MAX_PAGE);
        $rows = $this->events->page($session->account->accountId, $session->account->repositoryId, $after, max(1, $limit));
        return new Response(200, [
            'events' => array_map(static fn (array $row): array => [
                'event_id' => (int) $row['event_id'],
                'kind' => EventKind::from((int) $row['kind'])->label(),
                'reason' => $row['reason'] === null ? null : Reason::from((int) $row['reason'])->label(),
                'version_id' => $row['version_id'] === null ? null : bin2hex((string) $row['version_id']),
                'version_count' => (int) $row['version_count'],
                'eligible_at' => $row['eligible_at'] === null ? null : (int) $row['eligible_at'],
                'created_at' => (int) $row['created_at'],
            ], $rows),
            'more' => count($rows) === max(1, $limit),
        ]);
    }

    /** @param array<string, string> $path */
    public function scheduleRemoval(Request $request, array $path): Response
    {
        return $this->onVersion($request, $path, $this->operations->scheduleRemoval(...));
    }

    /** @param array<string, string> $path */
    public function recall(Request $request, array $path): Response
    {
        return $this->onVersion($request, $path, $this->operations->recall(...));
    }

    /** @param array<string, string> $path */
    public function releaseHold(Request $request, array $path): Response
    {
        return $this->onVersion($request, $path, $this->operations->releaseHold(...));
    }

    /** @param array<string, string> $path */
    public function scheduleClosure(Request $request, array $path): Response
    {
        $input = Input::fromRequest($request);
        return new Response(200, $this->closure->schedule(
            Input::pathId($path, 'account_id'),
            AccountApi::proof($input),
            $input->int('deletion_protection_days', 0, 0xffffffff),
        ) + ['state' => AccountState::ClosurePending->value]);
    }

    /** @param array<string, string> $path */
    public function cancelClosure(Request $request, array $path): Response
    {
        return new Response(200, $this->closure->cancel(
            Input::pathId($path, 'account_id'),
            AccountApi::proof(Input::fromRequest($request)),
        ) + ['state' => AccountState::Active->value]);
    }

    public function openLease(Session $session): Response
    {
        return $this->lease(201, $this->leases->open($session));
    }

    /** @param array<string, string> $path */
    public function renewLease(Session $session, array $path): Response
    {
        return $this->lease(200, $this->leases->renew($session, Input::pathId($path, 'lease_id')));
    }

    /** @param array<string, string> $path */
    public function releaseLease(Session $session, array $path): Response
    {
        $this->leases->release($session, Input::pathId($path, 'lease_id'));
        return new Response(200, ['released' => true]);
    }

    /**
     * @param array<string, string> $path
     * @param \Closure(string, \Bakkit\Server\Account\OperationProof, string): array<string, mixed> $operation
     */
    private function onVersion(Request $request, array $path, \Closure $operation): Response
    {
        $versionId = Input::pathId($path, 'version_id');
        return new Response(200, ['version_id' => bin2hex($versionId)] + $operation(
            Input::pathId($path, 'account_id'),
            AccountApi::proof(Input::fromRequest($request)),
            $versionId,
        ));
    }

    /** @param array{lease_id: string, expires_at: int} $lease */
    private function lease(int $status, array $lease): Response
    {
        return new Response($status, [
            'lease_id' => bin2hex($lease['lease_id']),
            'expires_at' => $lease['expires_at'],
            // For a client whose clock is not the server's.
            'lifetime_seconds' => max(0, $lease['expires_at'] - $this->clock->now()->getTimestamp()),
        ]);
    }
}
