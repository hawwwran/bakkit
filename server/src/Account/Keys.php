<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use PDO;

/** Registered public keys of a repository. A revoked key never becomes active again. */
final class Keys
{
    public const MAX_ACTIVE_DEVICES = 32;

    public function __construct(private readonly PDO $pdo, private readonly Clock $clock)
    {
    }

    public function find(string $repositoryId, string $keyId): ?Key
    {
        $statement = $this->pdo->prepare('SELECT * FROM account_keys WHERE repository_id = ? AND key_id = ?');
        $statement->execute([$repositoryId, $keyId]);
        $row = $statement->fetch();
        return $row === false ? null : self::fromRow($row);
    }

    /** @return list<Key> oldest first */
    public function devices(string $repositoryId): array
    {
        $statement = $this->pdo->prepare(
            'SELECT * FROM account_keys WHERE repository_id = ? AND role = ? ORDER BY created_at, key_id'
        );
        $statement->execute([$repositoryId, Role::Device->value]);
        return array_map(self::fromRow(...), $statement->fetchAll());
    }

    public function activeDeviceCount(string $repositoryId): int
    {
        $statement = $this->pdo->prepare(
            "SELECT COUNT(*) FROM account_keys WHERE repository_id = ? AND role = ? AND state = 'active'"
        );
        $statement->execute([$repositoryId, Role::Device->value]);
        return (int) $statement->fetchColumn();
    }

    /** @return string the key ID */
    public function add(string $repositoryId, Role $role, string $publicKey): string
    {
        $keyId = SignedMessage::keyId($role, $publicKey);
        $this->pdo->prepare(
            "INSERT INTO account_keys (repository_id, key_id, role, public_key, state, created_at)
             VALUES (?, ?, ?, ?, 'active', ?)"
        )->execute([$repositoryId, $keyId, $role->value, $publicKey, $this->now()]);
        return $keyId;
    }

    public function revoke(string $repositoryId, string $keyId): void
    {
        $this->pdo->prepare(
            "UPDATE account_keys SET state = 'revoked', revoked_at = ?
              WHERE repository_id = ? AND key_id = ? AND state = 'active'"
        )->execute([$this->now(), $repositoryId, $keyId]);
    }

    /** The repository's data is gone, and with it what its keys were for. */
    public function deleteForRepository(string $repositoryId): void
    {
        $this->pdo->prepare('DELETE FROM account_keys WHERE repository_id = ?')->execute([$repositoryId]);
    }

    /** Every key of the repository, or only its device keys. */
    public function revokeAll(string $repositoryId, bool $devicesOnly = false): void
    {
        $sql = "UPDATE account_keys SET state = 'revoked', revoked_at = ? WHERE repository_id = ? AND state = 'active'";
        $arguments = [$this->now(), $repositoryId];
        if ($devicesOnly) {
            $sql .= ' AND role = ?';
            $arguments[] = Role::Device->value;
        }
        $this->pdo->prepare($sql)->execute($arguments);
    }

    /** @param array<string, mixed> $row */
    private static function fromRow(array $row): Key
    {
        return new Key(
            (string) $row['repository_id'],
            (string) $row['key_id'],
            Role::from((int) $row['role']),
            (string) $row['public_key'],
            $row['state'] === 'active',
            (string) $row['created_at'],
        );
    }

    private function now(): string
    {
        return $this->clock->now()->format(Database::TIME_FORMAT);
    }
}
