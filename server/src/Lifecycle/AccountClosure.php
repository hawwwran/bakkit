<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Account\Account;
use Bakkit\Server\Account\Accounts;
use Bakkit\Server\Account\Keys;
use Bakkit\Server\Account\OperationAuthorizer;
use Bakkit\Server\Account\OperationProof;
use Bakkit\Server\Account\Sessions;
use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Canonical;
use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Clock;
use Bakkit\Server\Storage\Uploads;

/**
 * Scheduling and cancelling the closure of an account (ADR 0008,
 * section 6; ADR 0010, section 6), each signed with the management key.
 * Scheduling removes nothing: it stops backups, fixes a deadline from the
 * server's policy and clock, and from then on the account's history stays
 * exactly as it is until the deadline or a cancellation.
 */
final class AccountClosure
{
    public function __construct(
        private readonly Clock $clock,
        private readonly int $protectionDays,
        private readonly OperationAuthorizer $authorizer,
        private readonly Accounts $accounts,
        private readonly Keys $keys,
        private readonly Sessions $sessions,
        private readonly Uploads $uploads,
        private readonly VersionLifecycle $versions,
        private readonly Events $events,
    ) {
    }

    /**
     * The days are the signer's acknowledgment of the server's policy, not
     * a value to set. A second request while one is pending is refused and
     * leaves the first deadline as it is.
     *
     * @return array{generation: int, closure_generation: int, eligible_at: int}
     * @throws ApiError
     */
    public function schedule(string $accountId, OperationProof $proof, int $acknowledgedDays): array
    {
        $parameters = (new Canonical(''))->u32($acknowledgedDays);
        return $this->authorizer->run(
            $accountId,
            $proof,
            Operation::ScheduleClosure,
            $parameters,
            function (Account $account) use ($acknowledgedDays): array {
                if ($acknowledgedDays !== $this->protectionDays) {
                    throw new ApiError(409, 'POLICY_MISMATCH');
                }
                $repositoryId = (string) $account->repositoryId;
                // Sessions first: the delete finds device keys by their role.
                $this->sessions->deleteForDevices($repositoryId);
                $this->keys->revokeAll($repositoryId, devicesOnly: true);
                // What was committed before this moment is protected; what was not is given up.
                $this->uploads->abortAll($account->accountId);
                $eligibleAt = $this->clock->now()->getTimestamp() + $this->protectionDays * 86400;
                $generation = $this->accounts->scheduleClosure($account, $this->protectionDays, $eligibleAt);
                $this->events->record($account->accountId, $repositoryId, EventKind::ClosureScheduled, eligibleAt: $eligibleAt);
                return [
                    'generation' => $generation,
                    'closure_generation' => $account->closureGeneration + 1,
                    'eligible_at' => $eligibleAt,
                ];
            },
        );
    }

    /**
     * Back to active, with the history as the closure froze it. Device keys
     * revoked by the closure stay revoked, held versions stay held, and a
     * version whose own deadline passed in the meantime starts a new one.
     *
     * @return array{generation: int}
     * @throws ApiError `TOO_LATE` once the data is being removed
     */
    public function cancel(string $accountId, OperationProof $proof): array
    {
        return $this->authorizer->run(
            $accountId,
            $proof,
            Operation::CancelClosure,
            new Canonical(''),
            function (Account $account): array {
                $generation = $this->accounts->cancelClosure($account);
                $this->versions->restartOverdue((string) $account->repositoryId);
                $this->events->record($account->accountId, $account->repositoryId, EventKind::ClosureCancelled);
                return ['generation' => $generation];
            },
        );
    }
}
