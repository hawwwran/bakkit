<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use PDO;

/**
 * Stored and reserved bytes of each account and of the whole server
 * (ADR 0009, section 5). Every method belongs inside a transaction that
 * called `lock()` first: the account's row is locked before the server's,
 * always in that order.
 *
 * The columns are unsigned, so releasing more than was counted fails the
 * transaction instead of producing a negative or wrapped number.
 */
final class Usage
{
    /** What an object costs besides its ciphertext: its rows. */
    public const OBJECT_OVERHEAD_BYTES = 256;

    private const SERVER = "\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

    public function __construct(private readonly PDO $pdo)
    {
    }

    public static function charge(int $ciphertextBytes): int
    {
        return $ciphertextBytes + self::OBJECT_OVERHEAD_BYTES;
    }

    /** @return array{account: array{stored: int, reserved: int}, server: array{stored: int, reserved: int}} */
    public function lock(string $accountId): array
    {
        // An account's first use creates its row. The check must not lock:
        // a locking read of a row that is not there takes a gap lock, and
        // two accounts doing that at once would deadlock on their inserts.
        // The server's row comes with the migration.
        $exists = $this->pdo->prepare('SELECT 1 FROM storage_usage WHERE subject = ?');
        $exists->execute([$accountId]);
        if ($exists->fetchColumn() === false) {
            $this->pdo->prepare('INSERT IGNORE INTO storage_usage (subject, stored_bytes, reserved_bytes) VALUES (?, 0, 0)')
                ->execute([$accountId]);
        }
        $select = $this->pdo->prepare('SELECT stored_bytes, reserved_bytes FROM storage_usage WHERE subject = ? FOR UPDATE');
        $read = static function (string $subject) use ($select): array {
            $select->execute([$subject]);
            $row = $select->fetch();
            if ($row === false) {
                throw new \LogicException('storage usage has no row for the server; run the migrations');
            }
            return ['stored' => (int) $row['stored_bytes'], 'reserved' => (int) $row['reserved_bytes']];
        };
        return ['account' => $read($accountId), 'server' => $read(self::SERVER)];
    }

    /** @return array{stored: int, reserved: int} without locking, for reports */
    public function of(string $accountId): array
    {
        $select = $this->pdo->prepare('SELECT stored_bytes, reserved_bytes FROM storage_usage WHERE subject = ?');
        $select->execute([$accountId]);
        $row = $select->fetch();
        return $row === false
            ? ['stored' => 0, 'reserved' => 0]
            : ['stored' => (int) $row['stored_bytes'], 'reserved' => (int) $row['reserved_bytes']];
    }

    public function reserve(string $accountId, int $bytes): void
    {
        $this->change($accountId, 0, $bytes);
    }

    public function release(string $accountId, int $bytes): void
    {
        $this->change($accountId, 0, -$bytes);
    }

    /** A planned object was published: its reservation ends and its stored charge begins. */
    public function store(string $accountId, int $reservedBytes, int $storedBytes): void
    {
        $this->change($accountId, $storedBytes, -$reservedBytes);
    }

    /** The bytes of a stored object are gone. */
    public function remove(string $accountId, int $storedBytes): void
    {
        $this->change($accountId, -$storedBytes, 0);
    }

    /** @return array{stored: int, reserved: int} of the whole server, without locking */
    public function ofServer(): array
    {
        return $this->of(self::SERVER);
    }

    private function change(string $accountId, int $stored, int $reserved): void
    {
        if ($stored === 0 && $reserved === 0) {
            return;
        }
        $update = $this->pdo->prepare(
            'UPDATE storage_usage
                SET stored_bytes = stored_bytes + ?, reserved_bytes = reserved_bytes + ?
              WHERE subject = ?'
        );
        foreach ([$accountId, self::SERVER] as $subject) {
            $update->execute([$stored, $reserved, $subject]);
            if ($update->rowCount() !== 1) {
                throw new \LogicException('storage usage was changed without being locked first');
            }
        }
    }
}
