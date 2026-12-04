<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\SignedMessage;
use PDO;

/** First claim of an unclaimed account (ADR 0008, section 3). */
final class Claims
{
    /** Format v1 recovery envelope: fixed length, magic and bounded KDF cost (ADR 0007, section 8). */
    private const ENVELOPE_LEN = 189;
    private const ENVELOPE_MAGIC = 'BKE1';
    private const KDF_ARGON2ID = 1;
    private const KDF_MEMORY_KIB = [19 * 1024, 256 * 1024];
    private const KDF_ITERATIONS = [1, 10];
    private const KDF_PARALLELISM = [1, 4];

    public function __construct(
        private readonly PDO $pdo,
        private readonly string $serverId,
        private readonly Accounts $accounts,
        private readonly Repositories $repositories,
        private readonly Keys $keys,
    ) {
    }

    /**
     * @return array{created: bool, account: Account, device_key_id: string}
     * @throws ApiError
     */
    public function claim(Account $account, ClaimRequest $request): array
    {
        if (!self::isEnvelope($request->envelope)) {
            throw ApiError::invalidRequest();
        }
        $publicKeys = [$request->managementPublicKey, $request->readPublicKey, $request->devicePublicKey];
        if (count(array_unique($publicKeys)) !== 3) {
            throw ApiError::invalidRequest();
        }
        $message = SignedMessage::claim(
            $this->serverId,
            $account->accountId,
            $request->epoch,
            $request->repositoryId,
            $request->idempotencyId,
            $request->managementPublicKey,
            $request->readPublicKey,
            $request->devicePublicKey,
            $request->envelope,
        );
        $proofs = [
            [$request->managementSignature, $request->managementPublicKey],
            [$request->readSignature, $request->readPublicKey],
            [$request->deviceSignature, $request->devicePublicKey],
        ];
        foreach ($proofs as [$signature, $publicKey]) {
            if (!SignedMessage::verify($signature, $message, $publicKey)) {
                throw ApiError::authenticationFailed();
            }
        }
        $claimRequest = hash('sha256', $message, true);
        $deviceKeyId = SignedMessage::keyId(Role::Device, $request->devicePublicKey);

        $this->pdo->beginTransaction();
        try {
            $won = $request->epoch === $account->epoch
                && $this->accounts->claim($account, $request->repositoryId, $request->idempotencyId, $claimRequest);
            if ($won) {
                $this->repositories->create($request->repositoryId, $account, $request->envelope);
                $this->keys->add($request->repositoryId, Role::Management, $request->managementPublicKey);
                $this->keys->add($request->repositoryId, Role::Read, $request->readPublicKey);
                $this->keys->add($request->repositoryId, Role::Device, $request->devicePublicKey);
            }
            $this->pdo->commit();
        } catch (\PDOException $error) {
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            if (self::isDuplicateKey($error)) {
                // The repository ID exists already; the claim of the account is rolled back with it.
                throw new ApiError(409, 'REPOSITORY_ID_USED');
            }
            throw $error;
        } catch (\Throwable $error) {
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }

        $current = $this->accounts->byId($account->accountId);
        if ($current === null) {
            throw new \LogicException('an account row disappeared');
        }
        if ($won) {
            return ['created' => true, 'account' => $current, 'device_key_id' => $deviceKeyId];
        }
        $isRetry = $current->state !== AccountState::Unclaimed
            && $current->epoch === $request->epoch
            && $current->claimIdempotencyId === $request->idempotencyId
            && $current->claimRequest !== null
            && hash_equals($current->claimRequest, $claimRequest);
        if ($isRetry) {
            return ['created' => false, 'account' => $current, 'device_key_id' => $deviceKeyId];
        }
        throw new ApiError(409, $current->epoch === $request->epoch ? 'ACCOUNT_ALREADY_CLAIMED' : 'EPOCH_MISMATCH');
    }

    /**
     * The server cannot open an envelope; it checks what it can so that a
     * claim does not store something no client would accept.
     */
    private static function isEnvelope(string $envelope): bool
    {
        if (strlen($envelope) !== self::ENVELOPE_LEN || !str_starts_with($envelope, self::ENVELOPE_MAGIC)) {
            return false;
        }
        $fields = unpack('Ckdf/Nmemory/Niterations/Nparallelism', $envelope, 4);
        return $fields !== false
            && $fields['kdf'] === self::KDF_ARGON2ID
            && self::within($fields['memory'], self::KDF_MEMORY_KIB)
            && self::within($fields['iterations'], self::KDF_ITERATIONS)
            && self::within($fields['parallelism'], self::KDF_PARALLELISM);
    }

    /** @param array{int, int} $range */
    private static function within(int $value, array $range): bool
    {
        return $value >= $range[0] && $value <= $range[1];
    }

    private static function isDuplicateKey(\PDOException $error): bool
    {
        // SQLITE_CONSTRAINT is also a failed CHECK; only the message tells them apart.
        return ($error->errorInfo[1] ?? null) === 19
            && str_starts_with((string) ($error->errorInfo[2] ?? ''), 'UNIQUE constraint failed');
    }
}
