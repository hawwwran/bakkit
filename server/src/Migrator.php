<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use PDO;

/**
 * Applies numbered schema migrations from `migrations/NNNN_name.php`.
 *
 * MariaDB and MySQL commit implicitly on DDL, so a migration cannot be rolled
 * back as one transaction. Instead every statement in a migration file must be
 * safe to run again (`IF NOT EXISTS` and the like): a run that dies half-way
 * is repaired by running the migrator once more. A named lock keeps two
 * deployments from migrating at the same time.
 */
final class Migrator
{
    private const LOCK_PREFIX = 'bakkit_migrate:';

    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly string $migrationsDir,
        private readonly int $lockTimeoutSeconds = 30,
    ) {
    }

    /**
     * Named locks are global to the SQL server, which on shared hosting is
     * shared with other tenants, so the name carries the database. Hashed to
     * stay under MySQL's 64-character limit for lock names.
     */
    private function lockName(): string
    {
        $database = (string) $this->pdo->query('SELECT DATABASE()')->fetchColumn();
        return self::LOCK_PREFIX . substr(hash('sha256', $database), 0, 32);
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
     * @throws \RuntimeException when the lock is busy or the schema is newer than the code
     */
    public function migrate(): array
    {
        $lock = $this->pdo->prepare('SELECT GET_LOCK(?, ?)');
        $lock->execute([$this->lockName(), $this->lockTimeoutSeconds]);
        if ((int) $lock->fetchColumn() !== 1) {
            throw new \RuntimeException('another migration is running');
        }
        try {
            $this->pdo->exec(
                'CREATE TABLE IF NOT EXISTS schema_migrations (
                    version INT UNSIGNED NOT NULL PRIMARY KEY,
                    name VARCHAR(100) NOT NULL,
                    applied_at DATETIME(6) NOT NULL
                ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin'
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
            return $applied;
        } finally {
            $this->pdo->prepare('SELECT RELEASE_LOCK(?)')->execute([$this->lockName()]);
        }
    }

    private function hasMigrationsTable(): bool
    {
        return $this->pdo->query("SHOW TABLES LIKE 'schema_migrations'")->fetchColumn() !== false;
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
