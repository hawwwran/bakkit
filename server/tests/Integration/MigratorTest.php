<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Database;
use Bakkit\Server\Migrator;

final class MigratorTest extends DatabaseTestCase
{
    public function testEmptyDatabaseIsAtVersionZero(): void
    {
        self::assertSame(0, $this->migrator()->currentVersion());
    }

    public function testMigrateAppliesEveryShippedMigrationOnce(): void
    {
        $migrator = $this->migrator();
        $latest = $migrator->latestVersion();
        self::assertGreaterThanOrEqual(1, $latest);

        self::assertSame(range(1, $latest), $migrator->migrate());
        self::assertSame($latest, $migrator->currentVersion());
        self::assertSame([], $migrator->migrate(), 'a second run has nothing to apply');

        $row = $this->pdo->query('SELECT name, applied_at FROM schema_migrations WHERE version = 1')->fetch();
        self::assertSame('0001_server_state', $row['name']);
        self::assertSame('2026-01-01 12:00:00.000000', $row['applied_at']);
    }

    public function testTablesUseInnoDb(): void
    {
        $this->migrator()->migrate();
        $engines = $this->pdo->query(
            'SELECT TABLE_NAME, ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE()'
        )->fetchAll(\PDO::FETCH_KEY_PAIR);
        self::assertNotEmpty($engines);
        foreach ($engines as $table => $engine) {
            self::assertSame('InnoDB', $engine, $table);
        }
    }

    /** A run that died after its DDL but before it was recorded is repaired by running again. */
    public function testHalfAppliedMigrationIsCompletedByTheNextRun(): void
    {
        $migration = require self::serverDir() . '/migrations/0001_server_state.php';
        $this->pdo->exec($migration[0]);

        self::assertSame(0, $this->migrator()->currentVersion());
        self::assertContains(1, $this->migrator()->migrate());
        self::assertSame($this->migrator()->latestVersion(), $this->migrator()->currentVersion());
    }

    public function testSchemaNewerThanTheCodeIsRefused(): void
    {
        $migrator = $this->migrator();
        $migrator->migrate();
        $this->pdo->prepare('INSERT INTO schema_migrations (version, name, applied_at) VALUES (?, ?, ?)')
            ->execute([9999, '9999_from_the_future', $this->clock->now()->format(Database::TIME_FORMAT)]);

        $this->expectException(\RuntimeException::class);
        $this->expectExceptionMessage('newer than this code');
        $migrator->migrate();
    }

    /** The lock name the migrator must use: one per database, see Migrator::lockName(). */
    private function lockName(): string
    {
        $database = (string) $this->pdo->query('SELECT DATABASE()')->fetchColumn();
        self::assertNotSame('', $database);
        return 'bakkit_migrate:' . substr(hash('sha256', $database), 0, 32);
    }

    public function testMigrationIsRefusedWhileAnotherOneHoldsTheLock(): void
    {
        $other = Database::connect($this->config);
        $holdLock = $other->prepare('SELECT GET_LOCK(?, 0)');
        $holdLock->execute([$this->lockName()]);
        self::assertSame(1, (int) $holdLock->fetchColumn());
        $impatient = new Migrator($this->pdo, $this->clock, self::serverDir() . '/migrations', lockTimeoutSeconds: 1);
        $started = microtime(true);
        try {
            $impatient->migrate();
            self::fail('migrate() ran while another connection held the migration lock');
        } catch (\RuntimeException $error) {
            self::assertSame('another migration is running', $error->getMessage());
        } finally {
            $other->prepare('SELECT RELEASE_LOCK(?)')->execute([$this->lockName()]);
        }
        self::assertSame(0, $this->migrator()->currentVersion());
        self::assertGreaterThanOrEqual(0.9, microtime(true) - $started, 'the migrator waited for the lock');
    }

    /** Named locks are global to the SQL server; a neighbour's must not block this database. */
    public function testALockHeldForAnotherDatabaseDoesNotBlock(): void
    {
        $neighbour = Database::connect($this->config);
        $otherDatabase = 'bakkit_migrate:' . substr(hash('sha256', 'some_other_database'), 0, 32);
        foreach (['bakkit_migrate', $otherDatabase] as $name) {
            $holdLock = $neighbour->prepare('SELECT GET_LOCK(?, 0)');
            $holdLock->execute([$name]);
            self::assertSame(1, (int) $holdLock->fetchColumn());
        }
        $impatient = new Migrator($this->pdo, $this->clock, self::serverDir() . '/migrations', lockTimeoutSeconds: 1);
        self::assertNotSame([], $impatient->migrate());
    }
}
