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

    /**
     * A server that ran before the lifecycle existed: what its versions
     * reach is marked as committed, what no version reaches is not, and a
     * closure or a retired repository from that time gets the longest delay.
     */
    public function testUpgradeToTheLifecycleProtectsWhatWasCommittedBefore(): void
    {
        $before = $this->storageDir . '/migrations-before';
        mkdir($before);
        foreach (['0001', '0002', '0003'] as $prefix) {
            $file = (glob(self::serverDir() . "/migrations/{$prefix}_*.php") ?: [])[0];
            copy($file, $before . '/' . basename($file));
        }
        self::assertSame([1, 2, 3], $this->migrator($before)->migrate());

        $repository = str_repeat("\x01", 16);
        $retired = str_repeat("\x02", 16);
        $account = str_repeat("\x0a", 16);
        $time = '2025-12-01 00:00:00.000000';
        $this->pdo->prepare(
            "INSERT INTO accounts (account_id, handle, alias, state, epoch, generation, repository_id, closure_scheduled_at, created_at, updated_at)
             VALUES (?, 'owner', '', 'closure_pending', 2, 5, ?, ?, ?, ?)"
        )->execute([$account, $repository, $time, $time, $time]);
        $addRepository = $this->pdo->prepare(
            'INSERT INTO repositories (repository_id, account_id, epoch, envelope, state, created_at, retired_at) VALUES (?, ?, ?, ?, ?, ?, ?)'
        );
        $addRepository->execute([$repository, $account, 2, 'envelope', 'active', $time, null]);
        $addRepository->execute([$retired, $account, 1, 'envelope', 'retired', $time, $time]);

        // type 1 chunk, 2 manifest, 3 chunk list
        $objects = [
            'manifest' => [2, str_repeat('M', 16)],
            'list' => [3, str_repeat('L', 16)],
            'chunk of the list' => [1, str_repeat('C', 32)],
            'chunk of the manifest' => [1, str_repeat('D', 32)],
            'chunk nothing refers to' => [1, str_repeat('O', 32)],
            'manifest no version names' => [2, str_repeat('N', 16)],
            'its chunk' => [1, str_repeat('P', 32)],
        ];
        $addObject = $this->pdo->prepare(
            "INSERT INTO objects (repository_id, object_type, object_id, size, sha256, reference_digest, state, stored_at)
             VALUES (?, ?, ?, 10, REPEAT('s', 32), REPEAT('d', 32), 'stored', ?)"
        );
        foreach ($objects as [$type, $id]) {
            $addObject->execute([$repository, $type, $id, $time]);
        }
        $addEdge = $this->pdo->prepare(
            'INSERT INTO object_references (repository_id, parent_type, parent_id, child_type, child_id) VALUES (?, ?, ?, ?, ?)'
        );
        foreach ([['manifest', 'list'], ['list', 'chunk of the list'], ['manifest', 'chunk of the manifest'], ['manifest no version names', 'its chunk']] as [$parent, $child]) {
            $addEdge->execute([$repository, ...$objects[$parent], ...$objects[$child]]);
        }
        $this->pdo->prepare(
            "INSERT INTO versions (repository_id, commit_seq, version_id, file_id, root_id, kind, manifest_id, reference_digest, upload_id, key_id, received_at)
             VALUES (?, 1, ?, REPEAT('f', 16), REPEAT('r', 16), 1, ?, REPEAT('d', 32), REPEAT('u', 16), REPEAT('k', 16), ?)"
        )->execute([$repository, $objects['manifest'][1], $objects['manifest'][1], $time]);

        self::assertSame([4], $this->migrator()->migrate());
        $read = function (): array {
            $committed = [];
            foreach ($this->pdo->query('SELECT object_id, committed, release_candidate FROM objects')->fetchAll() as $row) {
                self::assertSame(0, (int) $row['release_candidate']);
                $committed[$row['object_id'][0]] = (int) $row['committed'];
            }
            ksort($committed);
            return [
                $committed,
                $this->pdo->query('SELECT state, deletion_generation, eligible_at FROM versions')->fetchAll(\PDO::FETCH_NUM),
                $this->pdo->query(
                    "SELECT state, purge_delay_days, purge_eligible_at, last_commit_seq FROM repositories ORDER BY state"
                )->fetchAll(\PDO::FETCH_NUM),
                $this->pdo->query('SELECT state, closure_generation, closure_delay_days, closure_eligible_at FROM accounts')->fetchAll(\PDO::FETCH_NUM),
            ];
        };
        [$committed, $versions, $repositories, $accounts] = $state = $read();
        self::assertSame(['C' => 1, 'D' => 1, 'L' => 1, 'M' => 1, 'N' => 0, 'O' => 0, 'P' => 0], $committed);
        self::assertSame([['retained', 0, null]], $versions);
        // The database's own clock counts here: the migration runs before any PHP clock is asked.
        $thirtyDays = (int) $this->pdo->query('SELECT UNIX_TIMESTAMP()')->fetchColumn() + 30 * 86400;
        // The commit counter starts where the versions that exist end.
        self::assertSame([['active', null, null, 1]], [$repositories[0]]);
        self::assertSame(['retired', 30, 0], [$repositories[1][0], $repositories[1][1], $repositories[1][3]]);
        self::assertEqualsWithDelta($thirtyDays, $repositories[1][2], 60);
        self::assertSame(['closure_pending', 1, 30], array_slice($accounts[0], 0, 3));
        self::assertEqualsWithDelta($thirtyDays, $accounts[0][3], 60);

        // Run by hand a second time, as after a migration that was interrupted, nothing moves.
        sleep(1);
        foreach (require self::serverDir() . '/migrations/0004_lifecycle.php' as $statement) {
            $this->pdo->exec($statement);
        }
        self::assertSame($state, $read());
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
