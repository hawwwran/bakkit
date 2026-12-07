<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Config;
use Bakkit\Server\Cron;
use Bakkit\Server\Diagnostics\Check;
use Bakkit\Server\Diagnostics\Diagnostics;
use Bakkit\Server\Lifecycle\ClockGuard;
use Bakkit\Server\ServerState;
use Bakkit\Server\Tests\TestEnvironment;

final class DiagnosticsTest extends DatabaseTestCase
{
    /**
     * @param list<Check> $checks
     * @return array<string, bool>
     */
    private static function outcomes(array $checks): array
    {
        $outcomes = [];
        foreach ($checks as $check) {
            $outcomes[$check->name] = $check->passed;
        }
        return $outcomes;
    }

    private function diagnostics(?Config $config = null): Diagnostics
    {
        return new Diagnostics($config ?? $this->config, $this->clock, self::serverDir());
    }

    private function initialize(): ServerState
    {
        $this->migrator()->migrate();
        $state = new ServerState($this->pdo, $this->clock);
        $state->setOnce(ServerState::SERVER_ID, TestEnvironment::SERVER_ID);
        return $state;
    }

    public function testInitializedServerPassesEveryCheck(): void
    {
        (new Cron($this->initialize(), $this->clock, TestEnvironment::SERVER_ID))->run();

        self::assertSame([
            'php-version' => true,
            'ed25519-verification' => true,
            'request-body' => true,
            'private-code' => true,
            'private-storage' => true,
            'database' => true,
            'schema' => true,
            'server-identity' => true,
            'accounts' => true,
            'cron' => true,
            'removal' => true,
        ], self::outcomes($this->diagnostics()->all()));
        self::assertSame(['.', '..'], scandir($this->storageDir), 'the storage check leaves nothing behind');
    }

    public function testUnmigratedDatabaseFailsTheSchemaCheck(): void
    {
        $outcomes = self::outcomes($this->diagnostics()->serving());
        self::assertTrue($outcomes['database']);
        self::assertFalse($outcomes['schema']);
        self::assertArrayNotHasKey('server-identity', $outcomes);
    }

    /** A configuration paired with another server's database must not serve. */
    public function testForeignServerIdFailsTheIdentityCheck(): void
    {
        $this->initialize();
        $other = TestEnvironment::config($this->storageDir, ['server_id' => 'srv_ffffffffffffffffffffffffffffffff']);
        self::assertFalse(self::outcomes($this->diagnostics($other)->serving())['server-identity']);
    }

    public function testStoppedCronFailsOnlyTheAdministratorReport(): void
    {
        (new Cron($this->initialize(), $this->clock, TestEnvironment::SERVER_ID))->run();
        $this->clock->advanceSeconds(Cron::MAX_HEARTBEAT_AGE_SECONDS + 1);

        self::assertFalse(self::outcomes($this->diagnostics()->all())['cron']);
        self::assertArrayNotHasKey('cron', self::outcomes($this->diagnostics()->serving()));

        $this->clock->advanceSeconds(-1);
        self::assertTrue(self::outcomes($this->diagnostics()->all())['cron']);
    }

    public function testRemovalStoppedByAClockJumpFailsOnlyTheAdministratorReport(): void
    {
        $state = $this->initialize();
        $guard = new ClockGuard($state, $this->clock);
        self::assertTrue($guard->observe());
        $this->clock->advanceSeconds(ClockGuard::MAX_STEP_SECONDS + 1);
        self::assertFalse($guard->observe());
        (new Cron($state, $this->clock, TestEnvironment::SERVER_ID))->run();

        $report = $this->diagnostics()->all();
        self::assertFalse(self::outcomes($report)['removal']);
        $detail = array_values(array_filter($report, static fn (Check $check): bool => $check->name === 'removal'))[0]->detail;
        self::assertStringContainsString('2026-01-01T12:00:00Z to 2026-01-02T12:00:01Z', $detail);
        self::assertStringContainsString('accept-clock', $detail);
        self::assertArrayNotHasKey('removal', self::outcomes($this->diagnostics()->serving()));

        $guard->accept();
        self::assertTrue(self::outcomes($this->diagnostics()->all())['removal']);
    }

    public function testMissingStorageDirectoryFails(): void
    {
        $this->initialize();
        $config = TestEnvironment::config($this->storageDir . '/missing');
        self::assertFalse(self::outcomes($this->diagnostics($config)->serving())['private-storage']);
    }

    public function testStorageInsideThePublishedDirectoryFails(): void
    {
        $this->initialize();
        $config = TestEnvironment::config(self::serverDir() . '/public');
        self::assertFalse(self::outcomes($this->diagnostics($config)->serving())['private-storage']);
    }

    /** What bin/install.php recorded as published counts, not the development layout. */
    public function testCodeOrStorageInsideTheRecordedPublishedDirectoryFails(): void
    {
        $this->initialize();
        $site = TestEnvironment::temporaryDirectory();
        try {
            $outside = self::outcomes($this->diagnostics(TestEnvironment::config($this->storageDir, ['published_dir' => $site]))->all());
            self::assertTrue($outside['private-code']);
            self::assertTrue($outside['private-storage']);

            $release = TestEnvironment::config($this->storageDir, ['published_dir' => dirname(self::serverDir())]);
            self::assertFalse(self::outcomes($this->diagnostics($release)->all())['private-code']);

            $storage = TestEnvironment::config($this->storageDir, ['published_dir' => dirname($this->storageDir)]);
            self::assertFalse(self::outcomes($this->diagnostics($storage)->serving())['private-storage']);

            $missing = TestEnvironment::config($this->storageDir, ['published_dir' => $site . '/missing']);
            self::assertFalse(self::outcomes($this->diagnostics($missing)->all())['private-code']);
            // What cannot be compared does not pass, also where health asks.
            self::assertFalse(self::outcomes($this->diagnostics($missing)->serving())['private-storage']);
        } finally {
            TestEnvironment::removeDirectory($site);
        }
    }

    public function testReadOnlyStorageFails(): void
    {
        $this->initialize();
        chmod($this->storageDir, 0500);
        try {
            self::assertFalse(self::outcomes($this->diagnostics()->serving())['private-storage']);
            self::assertFalse(self::outcomes($this->diagnostics()->all())['private-storage']);
        } finally {
            chmod($this->storageDir, 0700);
        }
    }

    /** Objects are published by rename(), which copies between filesystems. */
    public function testStagingAndObjectsOnTwoFilesystemsFail(): void
    {
        $this->initialize();
        $elsewhere = '/dev/shm/bakkit-test-' . bin2hex(random_bytes(8));
        mkdir($elsewhere, 0700);
        try {
            symlink($elsewhere, $this->storageDir . '/objects');
            self::assertNotSame(stat($this->storageDir)['dev'], stat($elsewhere)['dev'], 'the test needs /dev/shm on a filesystem of its own');
            self::assertFalse(self::outcomes($this->diagnostics()->serving())['private-storage']);
            self::assertFalse(self::outcomes($this->diagnostics()->all())['private-storage']);
            rmdir($elsewhere);
            self::assertFalse(self::outcomes($this->diagnostics()->all())['private-storage'], 'a link to nothing');
        } finally {
            @unlink($this->storageDir . '/objects');
            @rmdir($elsewhere);
        }
        self::assertTrue(self::outcomes($this->diagnostics()->all())['private-storage']);
    }

    /** The public health check can be called by anyone, as often as they like. */
    public function testServingChecksDoNotWriteToStorage(): void
    {
        $this->initialize();
        $modified = filemtime($this->storageDir);
        sleep(1);
        self::assertTrue(self::outcomes($this->diagnostics()->serving())['private-storage']);
        clearstatcache();
        self::assertSame($modified, filemtime($this->storageDir), 'a file was created in storage_dir');
        self::assertSame(['.', '..'], scandir($this->storageDir));
    }

    public function testAMissingDatabaseFailsWithoutThrowingAndIsNotCreated(): void
    {
        $path = $this->storageDir . '/missing/bakkit.sqlite';
        $config = TestEnvironment::config($this->storageDir, ['database' => ['path' => $path]]);
        self::assertFalse(self::outcomes($this->diagnostics($config)->serving())['database']);
        mkdir(dirname($path));
        self::assertFalse(self::outcomes($this->diagnostics($config)->serving())['database']);
        self::assertFileDoesNotExist($path);
    }

    public function testADatabaseInsideThePublishedDirectoryFails(): void
    {
        $site = TestEnvironment::temporaryDirectory();
        try {
            $published = TestEnvironment::config($this->storageDir, ['published_dir' => dirname($this->config->databasePath)]);
            self::assertFalse(self::outcomes($this->diagnostics($published)->serving())['database']);
            $outside = TestEnvironment::config($this->storageDir, ['published_dir' => $site]);
            self::assertTrue(self::outcomes($this->diagnostics($outside)->serving())['database']);
        } finally {
            TestEnvironment::removeDirectory($site);
        }
    }
}
