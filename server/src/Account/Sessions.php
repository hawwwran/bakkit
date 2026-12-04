<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use PDO;

/**
 * Short-lived bearer tokens (ADR 0008, section 5). Only the SHA-256 of a
 * token is stored, and a token is checked against the current state of its
 * account and key on every use, so revocation needs no token list.
 */
final class Sessions
{
    public const LIFETIME_SECONDS = 900;
    public const TOKEN_LEN = 32;

    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly string $serverId,
        private readonly Accounts $accounts,
        private readonly Keys $keys,
        private readonly Challenges $challenges,
    ) {
    }

    /**
     * Exchanges a signed session challenge for a token.
     *
     * @return array{token: string, scope: Scope, expires_at: int}
     * @throws ApiError
     */
    public function open(string $accountId, string $challengeId, string $signature): array
    {
        $challenge = $this->challenges->consume($accountId, $challengeId);
        $account = $this->accounts->byId($accountId);
        if ($challenge === null || $challenge->scope === null || $account === null) {
            throw ApiError::authenticationFailed();
        }
        $key = $this->keys->find($challenge->repositoryId, $challenge->keyId);
        if (
            $key === null
            || !self::mayOpen($account, $key, $challenge->scope)
            || $account->repositoryId !== $challenge->repositoryId
            || $account->epoch !== $challenge->epoch
        ) {
            throw ApiError::authenticationFailed();
        }
        $message = SignedMessage::session($challenge->binding($this->serverId), $challenge->scope);
        if (!SignedMessage::verify($signature, $message, $key->publicKey)) {
            throw ApiError::authenticationFailed();
        }

        $token = random_bytes(self::TOKEN_LEN);
        $now = $this->clock->now();
        $expiresAt = $now->getTimestamp() + self::LIFETIME_SECONDS;
        $this->pdo->prepare(
            'INSERT INTO sessions (token_hash, account_id, repository_id, epoch, key_id, scope, created_at, expires_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)'
        )->execute([
            hash('sha256', $token, true),
            $account->accountId,
            $challenge->repositoryId,
            $challenge->epoch,
            $key->keyId,
            $challenge->scope->value,
            $now->format(Database::TIME_FORMAT),
            $expiresAt,
        ]);
        return ['token' => $token, 'scope' => $challenge->scope, 'expires_at' => $expiresAt];
    }

    /**
     * The session behind a token, or null when the token is unknown or
     * expired, belongs to another account, or its key, epoch or account
     * state no longer allow it.
     */
    public function authenticate(string $accountId, string $token): ?Session
    {
        if (strlen($token) !== self::TOKEN_LEN) {
            return null;
        }
        $statement = $this->pdo->prepare('SELECT * FROM sessions WHERE token_hash = ? AND account_id = ?');
        $statement->execute([hash('sha256', $token, true), $accountId]);
        $row = $statement->fetch();
        if ($row === false || (int) $row['expires_at'] <= $this->clock->now()->getTimestamp()) {
            return null;
        }
        $account = $this->accounts->byId($accountId);
        $key = $this->keys->find((string) $row['repository_id'], (string) $row['key_id']);
        $scope = Scope::from((int) $row['scope']);
        if (
            $account === null
            || $key === null
            || !self::mayOpen($account, $key, $scope)
            || $account->repositoryId !== $row['repository_id']
            || $account->epoch !== (int) $row['epoch']
        ) {
            return null;
        }
        return new Session($account, $key->keyId, $key->role, $scope, (int) $row['expires_at']);
    }

    public function deleteForKey(string $repositoryId, string $keyId): void
    {
        $this->pdo->prepare('DELETE FROM sessions WHERE repository_id = ? AND key_id = ?')
            ->execute([$repositoryId, $keyId]);
    }

    public function deleteForAccount(string $accountId): void
    {
        $this->pdo->prepare('DELETE FROM sessions WHERE account_id = ?')->execute([$accountId]);
    }

    /** Sessions of device keys, whatever their scope. */
    public function deleteForDevices(string $repositoryId): void
    {
        $this->pdo->prepare(
            'DELETE FROM sessions
              WHERE repository_id = ? AND EXISTS (
                    SELECT 1 FROM account_keys k
                     WHERE k.repository_id = sessions.repository_id AND k.key_id = sessions.key_id AND k.role = ?)'
        )->execute([$repositoryId, Role::Device->value]);
    }

    /** Cron: tokens nobody can use any more. */
    public function deleteExpired(): int
    {
        $delete = $this->pdo->prepare('DELETE FROM sessions WHERE rowid IN (SELECT rowid FROM sessions WHERE expires_at <= ? LIMIT 1000)');
        $delete->execute([$this->clock->now()->getTimestamp()]);
        return $delete->rowCount();
    }

    /**
     * Whether this key may hold a session of this scope right now. The one
     * rule for issuing a challenge, opening a session and using a token.
     * While closure is pending only the read credential keeps working:
     * device sessions and every backup session stop.
     */
    public static function mayOpen(Account $account, Key $key, Scope $scope): bool
    {
        if (!$key->active || $key->repositoryId !== $account->repositoryId || !$key->role->mayOpen($scope)) {
            return false;
        }
        return match ($account->state) {
            AccountState::Unclaimed, AccountState::Purging, AccountState::Closed => false,
            AccountState::Active => true,
            AccountState::ClosurePending => $key->role === Role::Read && $scope === Scope::Read,
        };
    }
}
