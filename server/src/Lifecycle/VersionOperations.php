<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Account\Account;
use Bakkit\Server\Account\OperationAuthorizer;
use Bakkit\Server\Account\OperationProof;
use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Canonical;
use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\SignedMessage;

/**
 * What the owner can do to one version (ADR 0010, section 8), each call
 * signed with the management key for exactly that version. None of them
 * removes anything: the most a client can ask for is the start of the
 * server's delay.
 */
final class VersionOperations
{
    public function __construct(
        private readonly OperationAuthorizer $authorizer,
        private readonly VersionLifecycle $versions,
        private readonly Events $events,
    ) {
    }

    /**
     * Starts the delay for a version. Asking again changes nothing, and
     * the deadline of a version that is pending already stays as it is.
     *
     * @return array{state: string, reason: ?string, eligible_at: ?int, deletion_generation: int}
     * @throws ApiError
     */
    public function scheduleRemoval(string $accountId, OperationProof $proof, string $versionId): array
    {
        return $this->on($accountId, $proof, Operation::ScheduleRemoval, $versionId, function (Account $account, array $row): void {
            if ($row['state'] === 'held') {
                throw new ApiError(409, 'VERSION_HELD');
            }
            if ($row['state'] !== 'retained') {
                return;
            }
            $eligibleAt = $this->versions->schedule((string) $account->repositoryId, (int) $row['commit_seq'], Reason::Requested);
            $this->events->record(
                $account->accountId,
                $account->repositoryId,
                EventKind::RemovalRequested,
                Reason::Requested,
                (string) $row['version_id'],
                1,
                $eligibleAt,
            );
            $restored = $this->versions->restoreNeeded((string) $account->repositoryId, (string) $row['file_id']);
            if ($restored > 0) {
                $this->events->record($account->accountId, $account->repositoryId, EventKind::VersionsRestored, versionCount: $restored);
            }
        });
    }

    /**
     * Takes a pending version out of collection and holds it until the
     * owner releases it.
     *
     * @return array{state: string, reason: ?string, eligible_at: ?int, deletion_generation: int}
     * @throws ApiError
     */
    public function recall(string $accountId, OperationProof $proof, string $versionId): array
    {
        return $this->on($accountId, $proof, Operation::RecallVersion, $versionId, function (Account $account, array $row): void {
            if ($row['state'] === 'retained') {
                throw new ApiError(409, 'VERSION_NOT_PENDING');
            }
            if ($row['state'] === 'pending') {
                $this->versions->hold((string) $account->repositoryId, (int) $row['commit_seq']);
                $this->events->record(
                    $account->accountId,
                    $account->repositoryId,
                    EventKind::VersionRecalled,
                    versionId: (string) $row['version_id'],
                    versionCount: 1,
                );
            }
        });
    }

    /**
     * @return array{state: string, reason: ?string, eligible_at: ?int, deletion_generation: int}
     * @throws ApiError
     */
    public function releaseHold(string $accountId, OperationProof $proof, string $versionId): array
    {
        return $this->on($accountId, $proof, Operation::ReleaseHold, $versionId, function (Account $account, array $row): void {
            if ($row['state'] !== 'held') {
                return;
            }
            $eligibleAt = $this->versions->release((string) $account->repositoryId, $row);
            $this->events->record(
                $account->accountId,
                $account->repositoryId,
                EventKind::HoldReleased,
                $eligibleAt === 0 ? null : Reason::Released,
                (string) $row['version_id'],
                1,
                $eligibleAt === 0 ? null : $eligibleAt,
            );
        });
    }

    /**
     * @param \Closure(Account, array<string, mixed>): void $apply with the locked row of a version that can still be read
     * @return array{state: string, reason: ?string, eligible_at: ?int, deletion_generation: int}
     */
    private function on(string $accountId, OperationProof $proof, Operation $operation, string $versionId, \Closure $apply): array
    {
        $target = (new Canonical(''))->fixed($versionId, SignedMessage::ID_LEN);
        return $this->authorizer->run($accountId, $proof, $operation, $target, function (Account $account) use ($versionId, $apply): array {
            $repositoryId = (string) $account->repositoryId;
            $row = $this->versions->find($repositoryId, $versionId);
            if ($row === null) {
                throw new ApiError(404, 'VERSION_NOT_FOUND');
            }
            if ($row['state'] === 'purging') {
                // The collector had the lock first. Its work is not undone.
                throw new ApiError(409, 'TOO_LATE');
            }
            $apply($account, $row);
            return VersionLifecycle::describe($this->versions->find($repositoryId, $versionId) ?? $row);
        });
    }
}
