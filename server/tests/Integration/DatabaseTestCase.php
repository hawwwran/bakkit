<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Config;
use Bakkit\Server\Migrator;
use Bakkit\Server\Tests\FixedClock;
use Bakkit\Server\Tests\TestEnvironment;
use PDO;
use PHPUnit\Framework\TestCase;

/** Base for tests on a real SQLite database of their own. */
abstract class DatabaseTestCase extends TestCase
{
    protected Config $config;
    protected PDO $pdo;
    protected FixedClock $clock;
    protected string $storageDir;
    private string $databaseDir;

    protected function setUp(): void
    {
        $this->storageDir = TestEnvironment::temporaryDirectory();
        $this->databaseDir = TestEnvironment::temporaryDirectory();
        $this->pdo = TestEnvironment::freshDatabase($this->databaseDir);
        $this->config = TestEnvironment::config($this->storageDir);
        $this->clock = new FixedClock('2026-01-01T12:00:00Z');
    }

    protected function tearDown(): void
    {
        TestEnvironment::forgetDatabase();
        TestEnvironment::removeDirectory($this->storageDir);
        TestEnvironment::removeDirectory($this->databaseDir);
    }

    protected static function serverDir(): string
    {
        return dirname(__DIR__, 2);
    }

    protected function migrator(?string $migrationsDir = null): Migrator
    {
        return new Migrator($this->pdo, $this->clock, $migrationsDir ?? self::serverDir() . '/migrations');
    }
}
