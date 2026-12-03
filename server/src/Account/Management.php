<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Canonical;
use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\SignedMessage;

/**
 * Management of an account's device keys (ADR 0008, section 6), each call
 * signed for itself; see OperationAuthorizer. The operations on versions
 * and on the account's closure are in Bakkit\Server\Lifecycle.
 */
final class Management
{
    public function __construct(
        private readonly OperationAuthorizer $authorizer,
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
        return $this->authorizer->run(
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
        return $this->authorizer->run(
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
}
