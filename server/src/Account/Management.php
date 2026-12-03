<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Canonical;
use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\SignedMessage;
use PDO;

/**
 * Management operations (ADR 0008, section 6). There is no management
 * session: each call consumes its own challenge and verifies a signature
 * over exactly this operation, its target and the account generation.
 * Nothing here can change server policy or remove data.
 */
final class Management
{
    public function __construct(
        private readonly PDO $pdo,
        private readonly string $serverId,
        private readonly int $deletionProtectionDays,
        private readonly Accounts $accounts,
        private readonly Keys $keys,
        private readonly Challenges $challenges,
        private readonly Sessions $sessions,
    ) {
    }

    /**
     * @return array{device_key_id: string, generation: int}
     * @throws ApiError
     */
    public function enrollDevice(string $accountId, OperationProof $proof, string $devicePublicKey): array
    {
        $parameters = (new Canonical(''))->fixed($devicePublicKey, SignedMessage::PUBLIC_KEY_LEN);
        return $this->authorized(
            $accountId,
            $proof,
            Operation::EnrollDevice,
            $parameters,
            function (Account $account) use ($devicePublicKey): array {
                $repositoryId = (string) $account->repositoryId;
                $keyId = SignedMessage::keyId(Role::Device, $devicePublicKey);
                if ($this->keys->find($repositoryId, $keyId) !== null) {
                    // Also for a revoked key: it stays revoked, the device makes a new one.
                    throw new ApiError(409, 'KEY_ALREADY_REGISTERED');
                }
                if ($this->keys->activeDeviceCount($repositoryId) >= Keys::MAX_ACTIVE_DEVICES) {
                    throw new ApiError(409, 'TOO_MANY_DEVICES');
                }
                $this->keys->add($repositoryId, Role::Device, $devicePublicKey);
                return ['device_key_id' => $keyId, 'generation' => $this->accounts->raiseGeneration($account)];
            },
        );
    }

    /**
     * @return array{generation: int}
     * @throws ApiError
     */
    public function revokeDevice(string $accountId, OperationProof $proof, string $deviceKeyId): array
    {
        $parameters = (new Canonical(''))->fixed($deviceKeyId, SignedMessage::ID_LEN);
        return $this->authorized(
            $accountId,
            $proof,
            Operation::RevokeDevice,
            $parameters,
            function (Account $account) use ($deviceKeyId): array {
                $repositoryId = (string) $account->repositoryId;
                $key = $this->keys->find($repositoryId, $deviceKeyId);
                if ($key === null || $key->role !== Role::Device || !$key->active) {
                    throw new ApiError(404, 'DEVICE_NOT_FOUND');
                }
                $this->keys->revoke($repositoryId, $deviceKeyId);
                $this->sessions->deleteForKey($repositoryId, $deviceKeyId);
                $this->challenges->deleteForKey($repositoryId, $deviceKeyId);
                return ['generation' => $this->accounts->raiseGeneration($account)];
            },
        );
    }

    /**
     * Stops backups at once and starts the deletion-protection delay. The
     * days are the signer's acknowledgment of the server's policy, not a
     * value to set.
     *
     * @return array{generation: int}
     * @throws ApiError
     */
    public function scheduleClosure(string $accountId, OperationProof $proof, int $acknowledgedDays): array
    {
        $parameters = (new Canonical(''))->u32($acknowledgedDays);
        return $this->authorized(
            $accountId,
            $proof,
            Operation::ScheduleClosure,
            $parameters,
            function (Account $account) use ($acknowledgedDays): array {
                if ($acknowledgedDays !== $this->deletionProtectionDays) {
                    throw new ApiError(409, 'POLICY_MISMATCH');
                }
                $repositoryId = (string) $account->repositoryId;
                // Sessions first: the delete finds device keys by their role.
                $this->sessions->deleteForDevices($repositoryId);
                $this->keys->revokeAll($repositoryId, devicesOnly: true);
                return ['generation' => $this->accounts->setState($account, AccountState::ClosurePending)];
            },
        );
    }

    /**
     * Back to active. Device keys revoked by the closure stay revoked.
     *
     * @return array{generation: int}
     * @throws ApiError
     */
    public function cancelClosure(string $accountId, OperationProof $proof): array
    {
        return $this->authorized(
            $accountId,
            $proof,
            Operation::CancelClosure,
            new Canonical(''),
            fn (Account $account): array => [
                'generation' => $this->accounts->setState($account, AccountState::Active),
            ],
        );
    }

    /**
     * @template T of array
     * @param Canonical $target the operation's own parameters, after the generation
     * @param \Closure(Account): T $apply runs inside the transaction on the locked account
     * @return T
     * @throws ApiError
     */
    private function authorized(
        string $accountId,
        OperationProof $proof,
        Operation $operation,
        Canonical $target,
        \Closure $apply,
    ): array {
        // Outside the transaction: a challenge stays used when what follows fails.
        $challenge = $this->challenges->consume($accountId, $proof->challengeId);
        if ($challenge === null || $challenge->scope !== null) {
            throw ApiError::authenticationFailed();
        }

        $this->pdo->beginTransaction();
        try {
            $account = $this->accounts->lock($accountId);
            $key = $account === null ? null : $this->keys->find($challenge->repositoryId, $challenge->keyId);
            if (
                $account === null
                || $key === null
                || !$key->active
                || !$key->role->maySignOperations()
                || $account->repositoryId !== $challenge->repositoryId
                || $account->epoch !== $challenge->epoch
            ) {
                throw ApiError::authenticationFailed();
            }
            // The domain tag of `$target` is empty: its bytes continue the parameters.
            $parameters = pack('J', $proof->generation) . substr($target->finish(), 1);
            $message = SignedMessage::operation($challenge->binding($this->serverId), $operation, $parameters);
            if (!SignedMessage::verify($proof->signature, $message, $key->publicKey)) {
                throw ApiError::authenticationFailed();
            }
            if ($proof->generation !== $account->generation) {
                throw new ApiError(409, 'STALE_STATE');
            }
            if (!$account->state->allows($operation)) {
                throw new ApiError(409, 'ACCOUNT_STATE_FORBIDS');
            }
            $outcome = $apply($account);
            $this->pdo->commit();
            return $outcome;
        } catch (\Throwable $error) {
            $this->pdo->rollBack();
            throw $error;
        }
    }
}
