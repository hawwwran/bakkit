<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use PDO;

/**
 * Applies numbered schema migrations from `migrations/NNNN_name.php`.
 *
 * All of them run in one transaction with their records: SQLite takes DDL
 * into a transaction, so a run that dies half-way leaves the schema as it
 * was, and the transaction's write lock keeps a second migrator, and every
 * request that writes, waiting until it ends.
 */
final class Migrator
{
    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly string $migrationsDir,
    ) {
    }

    /** Highest migration number shipped with this code. */
    public function latestVersion(): int
    {
        $versions = array_keys($this->available());
        return $versions === [] ? 0 : max($versions);
    }

    /** Highest applied migration number, 0 for an empty database. */
    public function currentVersion(): int
    {
        if (!$this->hasMigrationsTable()) {
            return 0;
        }
        return (int) $this->pdo->query('SELECT COALESCE(MAX(version), 0) FROM schema_migrations')->fetchColumn();
    }

    /**
     * Whether the database has exactly the schema this code was written
     * for. Asked on every request, so it is one query; a database without
     * the migrations table is not current either. Any other database error
     * is thrown, not taken for an unfinished upgrade.
     */
    public function isCurrent(): bool
    {
        try {
            $applied = (int) $this->pdo->query('SELECT COALESCE(MAX(version), 0) FROM schema_migrations')->fetchColumn();
        } catch (\PDOException $error) {
            if ($this->hasMigrationsTable()) {
                throw $error;
            }
            return false;
        }
        return $applied === $this->latestVersion();
    }

    /**
     * @return list<int> versions applied by this call
     * @throws \RuntimeException when the schema is newer than the code
     * @throws \PDOException when another connection kept the write lock too long
     */
    public function migrate(): array
    {
        $this->pdo->beginTransaction();
        try {
            $this->pdo->exec(
                'CREATE TABLE IF NOT EXISTS schema_migrations (
                    version INTEGER NOT NULL PRIMARY KEY CHECK (version >= 0),
                    name TEXT NOT NULL,
                    applied_at TEXT NOT NULL
                ) STRICT'
            );
            $current = $this->currentVersion();
            if ($current > $this->latestVersion()) {
                // Running old code against a newer schema could misread or
                // damage lifecycle state, so refuse instead of guessing.
                throw new \RuntimeException(sprintf(
                    'database schema %d is newer than this code (%d)',
                    $current,
                    $this->latestVersion(),
                ));
            }
            $applied = [];
            foreach ($this->available() as $version => $file) {
                if ($version <= $current) {
                    continue;
                }
                foreach (require $file as $statement) {
                    $this->pdo->exec($statement);
                }
                $this->pdo->prepare('INSERT INTO schema_migrations (version, name, applied_at) VALUES (?, ?, ?)')
                    ->execute([$version, basename($file, '.php'), $this->clock->now()->format(Database::TIME_FORMAT)]);
                $applied[] = $version;
            }
            $this->pdo->commit();
            return $applied;
        } catch (\Throwable $error) {
            // SQLite ends a transaction itself on some errors, a full disk for one.
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }
    }

    private function hasMigrationsTable(): bool
    {
        return $this->pdo->query("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'schema_migrations'")->fetchColumn() !== false;
    }

    /** @return array<int, string> version => file, ascending */
    private function available(): array
    {
        $files = [];
        foreach (glob($this->migrationsDir . '/[0-9][0-9][0-9][0-9]_*.php') ?: [] as $file) {
            $files[(int) substr(basename($file), 0, 4)] = $file;
        }
        ksort($files);
        return $files;
    }
}
