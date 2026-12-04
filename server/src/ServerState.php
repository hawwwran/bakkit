<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use PDO;

/** Small named values the server itself keeps in SQL (`server_state`). */
final class ServerState
{
    public const SERVER_ID = 'server_id';
    public const CRON_HEARTBEAT = 'cron_heartbeat';

    public function __construct(private readonly PDO $pdo, private readonly Clock $clock)
    {
    }

    public function get(string $name): ?string
    {
        $statement = $this->pdo->prepare('SELECT value FROM server_state WHERE name = ?');
        $statement->execute([$name]);
        $value = $statement->fetchColumn();
        return $value === false ? null : (string) $value;
    }

    public function set(string $name, string $value): void
    {
        $this->pdo->prepare(
            'INSERT INTO server_state (name, value, updated_at) VALUES (?, ?, ?)
             ON CONFLICT (name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at'
        )->execute([$name, $value, $this->clock->now()->format(Database::TIME_FORMAT)]);
    }

    /**
     * Stores the value unless one exists, and returns the stored one. Two
     * concurrent callers get the same answer: the primary key decides.
     */
    public function setOnce(string $name, string $value): string
    {
        $this->pdo->prepare('INSERT OR IGNORE INTO server_state (name, value, updated_at) VALUES (?, ?, ?)')
            ->execute([$name, $value, $this->clock->now()->format(Database::TIME_FORMAT)]);
        return (string) $this->get($name);
    }
}
