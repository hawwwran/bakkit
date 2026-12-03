<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Auth;

/**
 * The exact bytes a client signs (ADR 0008). The server builds them from its
 * own state and the stored challenge, never from text the client sent, so a
 * signature made for another server, account, repository, epoch, key, scope
 * or challenge does not verify here.
 */
final class SignedMessage
{
    public const ID_LEN = 16;
    public const PUBLIC_KEY_LEN = 32;
    public const SIGNATURE_LEN = 64;
    public const NONCE_LEN = 32;

    public static function keyId(Role $role, string $publicKey): string
    {
        $encoded = (new Canonical('bakkit/v1/key-id'))
            ->u8($role->value)
            ->fixed($publicKey, self::PUBLIC_KEY_LEN)
            ->finish();
        return substr(hash('sha256', $encoded, true), 0, self::ID_LEN);
    }

    public static function claim(
        string $serverId,
        string $accountId,
        int $epoch,
        string $repositoryId,
        string $idempotencyId,
        string $managementPublicKey,
        string $readPublicKey,
        string $devicePublicKey,
        string $envelope,
    ): string {
        return (new Canonical('bakkit/v1/claim'))
            ->fixed($serverId, self::ID_LEN)
            ->fixed($accountId, self::ID_LEN)
            ->u64($epoch)
            ->fixed($repositoryId, self::ID_LEN)
            ->fixed($idempotencyId, self::ID_LEN)
            ->fixed($managementPublicKey, self::PUBLIC_KEY_LEN)
            ->fixed($readPublicKey, self::PUBLIC_KEY_LEN)
            ->fixed($devicePublicKey, self::PUBLIC_KEY_LEN)
            ->fixed(hash('sha256', $envelope, true), 32)
            ->finish();
    }

    public static function session(ChallengeBinding $binding, Scope $scope): string
    {
        return (new Canonical('bakkit/v1/session'))
            ->fixed($binding->serverId, self::ID_LEN)
            ->fixed($binding->accountId, self::ID_LEN)
            ->fixed($binding->repositoryId, self::ID_LEN)
            ->u64($binding->epoch)
            ->fixed($binding->keyId, self::ID_LEN)
            ->u8($scope->value)
            ->fixed($binding->challengeId, self::ID_LEN)
            ->fixed($binding->nonce, self::NONCE_LEN)
            ->i64($binding->expiresAt)
            ->finish();
    }

    public static function operation(ChallengeBinding $binding, Operation $operation, string $parameters): string
    {
        return (new Canonical('bakkit/v1/operation'))
            ->fixed($binding->serverId, self::ID_LEN)
            ->fixed($binding->accountId, self::ID_LEN)
            ->fixed($binding->repositoryId, self::ID_LEN)
            ->u64($binding->epoch)
            ->fixed($binding->keyId, self::ID_LEN)
            ->fixed($binding->challengeId, self::ID_LEN)
            ->fixed($binding->nonce, self::NONCE_LEN)
            ->i64($binding->expiresAt)
            ->u8($operation->value)
            ->bytes($parameters)
            ->finish();
    }

    /**
     * What a device signs to commit an upload (ADR 0009, section 6).
     *
     * @param list<\Bakkit\Server\Storage\VersionRequest> $versions
     */
    public static function commit(
        string $serverId,
        string $accountId,
        string $repositoryId,
        int $epoch,
        string $keyId,
        string $uploadId,
        array $versions,
    ): string {
        $message = (new Canonical('bakkit/v1/commit'))
            ->fixed($serverId, self::ID_LEN)
            ->fixed($accountId, self::ID_LEN)
            ->fixed($repositoryId, self::ID_LEN)
            ->u64($epoch)
            ->fixed($keyId, self::ID_LEN)
            ->fixed($uploadId, self::ID_LEN)
            ->u32(count($versions));
        foreach ($versions as $version) {
            $message
                ->fixed($version->versionId, self::ID_LEN)
                ->fixed($version->fileId, self::ID_LEN)
                ->fixed($version->rootId, self::ID_LEN)
                ->u8($version->kind)
                ->fixed($version->manifestId, self::ID_LEN)
                ->fixed($version->referenceDigest, 32);
        }
        return $message->finish();
    }

    /** Real Ed25519 through Sodium; malformed input is a failed verification, not an exception. */
    public static function verify(string $signature, string $message, string $publicKey): bool
    {
        if (strlen($signature) !== self::SIGNATURE_LEN || strlen($publicKey) !== self::PUBLIC_KEY_LEN) {
            return false;
        }
        try {
            return sodium_crypto_sign_verify_detached($signature, $message, $publicKey);
        } catch (\SodiumException) {
            return false;
        }
    }
}
