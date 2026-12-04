<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Canonical;
use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\SignedMessage;
use PDO;

/**
 * Runs one signed operation (ADR 0008, section 6). There is no management
 * session: each call consumes its own challenge and verifies a signature
 * over exactly this operation, its target and the account generation. What
 * the operation does runs in one transaction on the locked account.
 */
final class OperationAuthorizer
{
    public function __construct(
        private readonly PDO $pdo,
        private readonly string $serverId,
        private readonly Accounts $accounts,
        private readonly Keys $keys,
        private readonly Challenges $challenges,
    ) {
    }

    /**
     * @template T of array
     * @param Canonical $target the operation's own parameters, after the generation
     * @param \Closure(Account): T $apply runs inside the transaction on the locked account
     * @return T
     * @throws ApiError
     */
    public function run(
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
            $refusal = $account->state->refusal($operation);
            if ($refusal !== null) {
                throw new ApiError(409, $refusal);
            }
            $outcome = $apply($account);
            $this->pdo->commit();
            return $outcome;
        } catch (\Throwable $error) {
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }
    }
}
