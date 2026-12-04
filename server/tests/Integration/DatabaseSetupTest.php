<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Config;
use Bakkit\Server\Install\DatabaseSetup;
use Bakkit\Server\Tests\FixedClock;
use Bakkit\Server\Tests\TestEnvironment;
use PHPUnit\Framework\TestCase;

/** When migrating may create the database file (ADR 0015, section 1). */
final class DatabaseSetupTest extends TestCase
{
    private string $dir;
    private Config $config;

    protected function setUp(): void
    {
        $this->dir = TestEnvironment::temporaryDirectory();
        mkdir("$this->dir/storage");
        $this->config = TestEnvironment::config("$this->dir/storage", ['database' => ['path' => "$this->dir/bakkit.sqlite"]]);
    }

    protected function tearDown(): void
    {
        @chmod("$this->dir/storage/objects", 0700);
        TestEnvironment::removeDirectory($this->dir);
    }

    private function setUpDatabase(): DatabaseSetup
    {
        $setup = new DatabaseSetup($this->config, new FixedClock('2026-01-01T12:00:00Z'), dirname(__DIR__, 2));
        $setup->migrate();
        return $setup;
    }

    public function testANewDatabaseIsReadableByItsOwnerOnly(): void
    {
        // Held open: the write-ahead log is there while a connection is.
        $setup = $this->setUpDatabase();
        self::assertSame(0600, fileperms("$this->dir/bakkit.sqlite") & 0777);
        self::assertSame(0600, fileperms("$this->dir/bakkit.sqlite-wal") & 0777);
        unset($setup);
    }

    public function testNoNewDatabaseIsMadeBesideStoredObjects(): void
    {
        mkdir("$this->dir/storage/objects/0123", 0700, true);
        $this->expectExceptionMessage('storage_dir holds objects');
        $this->setUpDatabase();
    }

    public function testNoNewDatabaseIsMadeBesideObjectsThatCannotBeListed(): void
    {
        mkdir("$this->dir/storage/objects/0123", 0700, true);
        chmod("$this->dir/storage/objects", 0);
        try {
            $this->setUpDatabase();
            self::fail('a new database was made beside objects it could not see');
        } catch (\RuntimeException $error) {
            self::assertStringContainsString('storage_dir holds objects', $error->getMessage());
        }
        self::assertFileDoesNotExist("$this->dir/bakkit.sqlite");
    }
}
