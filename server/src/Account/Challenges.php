<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use PDO;

/** Single-use server challenges (ADR 0008, section 4). */
final class Challenges
{
    public const LIFETIME_SECONDS = 120;
    public const MAX_OPEN_PER_KEY = 5;

    private const PURPOSE_SESSION = 1;
    private const PURPOSE_OPERATION = 2;

    public function __construct(private readonly PDO $pdo, private readonly Clock $clock)
    {
    }

    /**
     * A key has at most MAX_OPEN_PER_KEY open challenges; a further one
     * replaces the oldest. Asking needs no credential, so refusing at the
     * limit would let anyone who knows a key ID lock that key out.
     *
     * @param ?Scope $scope the session scope asked for, null for an operation
     */
    public function issue(Account $account, Key $key, ?Scope $scope): Challenge
    {
        $now = $this->clock->now()->getTimestamp();
        $open = $this->pdo->prepare(
            'SELECT challenge_id FROM challenges
              WHERE repository_id = ? AND key_id = ? AND consumed_at IS NULL AND expires_at > ?
              ORDER BY expires_at DESC, challenge_id'
        );
        $open->execute([$key->repositoryId, $key->keyId, $now]);
        $replaced = array_slice($open->fetchAll(PDO::FETCH_COLUMN), self::MAX_OPEN_PER_KEY - 1);
        $delete = $this->pdo->prepare('DELETE FROM challenges WHERE challenge_id = ? AND consumed_at IS NULL');
        foreach ($replaced as $challengeId) {
            $delete->execute([$challengeId]);
        }

        $challenge = new Challenge(
            random_bytes(16),
            $account->accountId,
            $key->repositoryId,
            $account->epoch,
            $key->keyId,
            $scope,
            random_bytes(32),
            $now + self::LIFETIME_SECONDS,
        );
        $this->pdo->prepare(
            'INSERT INTO challenges
                (challenge_id, account_id, repository_id, epoch, key_id, purpose, scope, nonce, expires_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)'
        )->execute([
            $challenge->challengeId,
            $challenge->accountId,
            $challenge->repositoryId,
            $challenge->epoch,
            $challenge->keyId,
            $scope === null ? self::PURPOSE_OPERATION : self::PURPOSE_SESSION,
            $scope?->value ?? 0,
            $challenge->nonce,
            $challenge->expiresAt,
        ]);
        return $challenge;
    }

    /**
     * Marks the challenge used and returns it, or null when it is unknown,
     * expired, used before or belongs to another account. The update decides:
     * of concurrent callers one gets the challenge. Call it outside a
     * transaction, so a use that then fails its signature check stays used.
     */
    public function consume(string $accountId, string $challengeId): ?Challenge
    {
        $now = $this->clock->now();
        $update = $this->pdo->prepare(
            'UPDATE challenges SET consumed_at = ?
              WHERE challenge_id = ? AND account_id = ? AND consumed_at IS NULL AND expires_at > ?'
        );
        $update->execute([$now->format(Database::TIME_FORMAT), $challengeId, $accountId, $now->getTimestamp()]);
        if ($update->rowCount() !== 1) {
            return null;
        }
        $select = $this->pdo->prepare('SELECT * FROM challenges WHERE challenge_id = ?');
        $select->execute([$challengeId]);
        $row = $select->fetch();
        if ($row === false) {
            return null;
        }
        return new Challenge(
            (string) $row['challenge_id'],
            (string) $row['account_id'],
            (string) $row['repository_id'],
            (int) $row['epoch'],
            (string) $row['key_id'],
            (int) $row['purpose'] === self::PURPOSE_SESSION ? Scope::from((int) $row['scope']) : null,
            (string) $row['nonce'],
            (int) $row['expires_at'],
        );
    }

    public function deleteForKey(string $repositoryId, string $keyId): void
    {
        $this->pdo->prepare('DELETE FROM challenges WHERE repository_id = ? AND key_id = ?')
            ->execute([$repositoryId, $keyId]);
    }

    public function deleteForAccount(string $accountId): void
    {
        $this->pdo->prepare('DELETE FROM challenges WHERE account_id = ?')->execute([$accountId]);
    }

    /** Cron: rows nobody can use any more. */
    public function deleteExpired(): int
    {
        $delete = $this->pdo->prepare('DELETE FROM challenges WHERE rowid IN (SELECT rowid FROM challenges WHERE expires_at <= ? LIMIT 1000)');
        $delete->execute([$this->clock->now()->getTimestamp()]);
        return $delete->rowCount();
    }
}
