<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Database;
use Bakkit\Server\Migrator;
use Bakkit\Server\Tests\TestEnvironment;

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

    public function testEveryTableIsStrict(): void
    {
        $this->migrator()->migrate();
        $tables = $this->pdo->query("SELECT name, strict FROM pragma_table_list WHERE schema = 'main' AND name NOT LIKE 'sqlite_%'")
            ->fetchAll(\PDO::FETCH_KEY_PAIR);
        self::assertContains('objects', array_keys($tables));
        foreach ($tables as $table => $strict) {
            self::assertSame(1, $strict, $table);
        }
    }

    /** SQLite takes DDL into the transaction: a run that fails half-way leaves nothing behind. */
    public function testAFailedMigrationLeavesTheSchemaAsItWas(): void
    {
        $dir = TestEnvironment::temporaryDirectory();
        try {
            file_put_contents("$dir/0001_first.php", "<?php return ['CREATE TABLE first (id INTEGER PRIMARY KEY) STRICT'];");
            file_put_contents("$dir/0002_second.php", "<?php return ['CREATE TABLE second (id INTEGER PRIMARY KEY) STRICT', 'NOT SQL'];");
            try {
                $this->migrator($dir)->migrate();
                self::fail('a migration with a broken statement was applied');
            } catch (\PDOException) {
            }
            self::assertSame(0, $this->migrator($dir)->currentVersion());
            self::assertFalse($this->pdo->query("SELECT 1 FROM sqlite_schema WHERE name IN ('first', 'second')")->fetchColumn());
            self::assertFalse($this->pdo->inTransaction());

            file_put_contents("$dir/0002_second.php", "<?php return ['CREATE TABLE second (id INTEGER PRIMARY KEY) STRICT'];");
            self::assertSame([1, 2], $this->migrator($dir)->migrate());
        } finally {
            TestEnvironment::removeDirectory($dir);
        }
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

    /** A request or another migrator that is writing holds the write lock; the migration waits for it, and not for ever. */
    public function testAMigrationWaitsForAnotherConnectionsWrite(): void
    {
        $other = Database::connect($this->config);
        $other->beginTransaction();
        $this->pdo->setAttribute(\PDO::ATTR_TIMEOUT, 1);
        $started = microtime(true);
        try {
            $this->migrator()->migrate();
            self::fail('migrate() ran while another connection held the write lock');
        } catch (\PDOException $error) {
            self::assertStringContainsString('database is locked', $error->getMessage());
        } finally {
            $other->rollBack();
        }
        self::assertGreaterThanOrEqual(0.9, microtime(true) - $started, 'the migrator waited for the lock');
        self::assertSame(0, $this->migrator()->currentVersion());
        self::assertNotSame([], $this->migrator()->migrate(), 'once the other write is over, the migration runs');
    }
}
