<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Support;

use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\SignedMessage;

/**
 * What a client holds after setup: three Ed25519 key pairs, a repository ID
 * and an envelope. The envelope is random bytes in the format v1 frame; the
 * server cannot tell and must not need to.
 */
final class TestClient
{
    public readonly string $repositoryId;
    public readonly string $idempotencyId;
    public readonly string $envelope;
    /** @var array<int, string> Sodium key pairs by role value */
    private array $keyPairs = [];

    public function __construct()
    {
        $this->repositoryId = random_bytes(16);
        $this->idempotencyId = random_bytes(16);
        $this->envelope = 'BKE1' . pack('CNNN', 1, 65536, 3, 1) . random_bytes(189 - 17);
        foreach (Role::cases() as $role) {
            $this->keyPairs[$role->value] = sodium_crypto_sign_keypair();
        }
    }

    /** A further device of the same owner: same repository, a new device key. */
    public function withNewDevice(): self
    {
        $other = clone $this;
        $other->keyPairs[Role::Device->value] = sodium_crypto_sign_keypair();
        return $other;
    }

    public function publicKey(Role $role): string
    {
        return sodium_crypto_sign_publickey($this->keyPairs[$role->value]);
    }

    public function keyId(Role $role): string
    {
        return SignedMessage::keyId($role, $this->publicKey($role));
    }

    public function sign(Role $role, string $message): string
    {
        return sodium_crypto_sign_detached($message, sodium_crypto_sign_secretkey($this->keyPairs[$role->value]));
    }

    /** @return array<string, mixed> the JSON body of a first claim */
    public function claimBody(string $serverId, string $accountId, int $epoch): array
    {
        $message = SignedMessage::claim(
            $serverId,
            $accountId,
            $epoch,
            $this->repositoryId,
            $this->idempotencyId,
            $this->publicKey(Role::Management),
            $this->publicKey(Role::Read),
            $this->publicKey(Role::Device),
            $this->envelope,
        );
        return [
            'epoch' => $epoch,
            'repository_id' => bin2hex($this->repositoryId),
            'idempotency_id' => bin2hex($this->idempotencyId),
            'management_public_key' => bin2hex($this->publicKey(Role::Management)),
            'read_public_key' => bin2hex($this->publicKey(Role::Read)),
            'device_public_key' => bin2hex($this->publicKey(Role::Device)),
            'envelope' => bin2hex($this->envelope),
            'signatures' => [
                'management' => bin2hex($this->sign(Role::Management, $message)),
                'read' => bin2hex($this->sign(Role::Read, $message)),
                'device' => bin2hex($this->sign(Role::Device, $message)),
            ],
        ];
    }
}
