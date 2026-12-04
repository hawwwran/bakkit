<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Account\Accounts;
use Bakkit\Server\Account\Session;
use Bakkit\Server\ApiError;
use Bakkit\Server\Clock;
use PDO;

/**
 * Read leases (ADR 0010, section 5): while a repository has an open lease,
 * nothing of it begins to be removed. A restore or an export takes one so
 * that what it listed at its start is still there at its end.
 *
 * A lease delays removal and nothing else. It needs a read session, an
 * account has a few at most, each ends an hour after its last renewal and
 * three days after it was opened whatever is renewed. Whoever holds the
 * read key can open the next one, so the bound is on one lease and on what
 * an abandoned client leaves behind, not on an owner who keeps reading.
 */
final class Leases
{
    public const LIFETIME_SECONDS = 3600;
    public const MAX_AGE_SECONDS = 259200;
    public const MAX_PER_ACCOUNT = 4;

    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly Accounts $accounts,
    ) {
    }

    /**
     * @return array{lease_id: string, expires_at: int}
     * @throws ApiError
     */
    public function open(Session $session): array
    {
        return $this->locked($session, function (string $accountId, string $repositoryId, int $now) use ($session): array {
            $this->pdo->prepare('DELETE FROM read_leases WHERE account_id = ? AND expires_at <= ?')->execute([$accountId, $now]);
            $count = $this->pdo->prepare('SELECT COUNT(*) FROM read_leases WHERE account_id = ?');
            $count->execute([$accountId]);
            if ((int) $count->fetchColumn() >= self::MAX_PER_ACCOUNT) {
                throw new ApiError(409, 'TOO_MANY_LEASES');
            }
            $leaseId = random_bytes(16);
            $expiresAt = $now + self::LIFETIME_SECONDS;
            $this->pdo->prepare(
                'INSERT INTO read_leases (lease_id, account_id, repository_id, key_id, created_at, expires_at) VALUES (?, ?, ?, ?, ?, ?)'
            )->execute([$leaseId, $accountId, $repositoryId, $session->keyId, $now, $expiresAt]);
            return ['lease_id' => $leaseId, 'expires_at' => $expiresAt];
        });
    }

    /**
     * @return array{lease_id: string, expires_at: int}
     * @throws ApiError
     */
    public function renew(Session $session, string $leaseId): array
    {
        return $this->locked($session, function (string $accountId, string $repositoryId, int $now) use ($leaseId): array {
            $select = $this->pdo->prepare(
                'SELECT created_at, expires_at FROM read_leases WHERE lease_id = ? AND account_id = ? AND repository_id = ?'
            );
            $select->execute([$leaseId, $accountId, $repositoryId]);
            $lease = $select->fetch();
            // One that ran out is gone for good: in the gap, collection may have begun.
            if ($lease === false || (int) $lease['expires_at'] <= $now) {
                throw new ApiError(404, 'LEASE_NOT_FOUND');
            }
            $expiresAt = min($now + self::LIFETIME_SECONDS, (int) $lease['created_at'] + self::MAX_AGE_SECONDS);
            $this->pdo->prepare('UPDATE read_leases SET expires_at = ? WHERE lease_id = ?')->execute([$expiresAt, $leaseId]);
            return ['lease_id' => $leaseId, 'expires_at' => $expiresAt];
        });
    }

    /** @throws ApiError */
    public function release(Session $session, string $leaseId): void
    {
        $this->pdo->prepare('DELETE FROM read_leases WHERE lease_id = ? AND account_id = ?')
            ->execute([$leaseId, $session->account->accountId]);
    }

    /** For a caller that holds the account's lock, as every opening and renewal does. */
    public function protects(string $repositoryId): bool
    {
        $select = $this->pdo->prepare('SELECT 1 FROM read_leases WHERE repository_id = ? AND expires_at > ? LIMIT 1');
        $select->execute([$repositoryId, $this->clock->now()->getTimestamp()]);
        return $select->fetchColumn() !== false;
    }

    public function deleteExpired(): int
    {
        $delete = $this->pdo->prepare('DELETE FROM read_leases WHERE rowid IN (SELECT rowid FROM read_leases WHERE expires_at <= ? LIMIT 1000)');
        $delete->execute([$this->clock->now()->getTimestamp()]);
        return $delete->rowCount();
    }

    public function deleteForRepository(string $repositoryId): void
    {
        $this->pdo->prepare('DELETE FROM read_leases WHERE repository_id = ?')->execute([$repositoryId]);
    }

    /**
     * @template T
     * @param \Closure(string, string, int): T $work with the account ID, the repository ID and now
     * @return T
     */
    private function locked(Session $session, \Closure $work): mixed
    {
        $this->pdo->beginTransaction();
        try {
            // The collector decides under this lock too, so a lease is
            // either there before it looks or opened after it has decided.
            $account = $this->accounts->lock($session->account->accountId);
            if ($account === null || $account->repositoryId === null || $account->repositoryId !== $session->account->repositoryId) {
                throw ApiError::authenticationFailed();
            }
            $result = $work($account->accountId, $account->repositoryId, $this->clock->now()->getTimestamp());
            $this->pdo->commit();
            return $result;
        } catch (\Throwable $error) {
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }
    }
}
