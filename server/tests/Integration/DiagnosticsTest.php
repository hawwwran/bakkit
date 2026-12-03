<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Config;
use Bakkit\Server\Cron;
use Bakkit\Server\Diagnostics\Check;
use Bakkit\Server\Diagnostics\Diagnostics;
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
            'private-storage' => true,
            'database' => true,
            'schema' => true,
            'server-identity' => true,
            'accounts' => true,
            'cron' => true,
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

    public function testUnreachableDatabaseFailsWithoutThrowing(): void
    {
        $config = TestEnvironment::config($this->storageDir, ['database' => [
            'dsn' => 'mysql:host=127.0.0.1;port=1;dbname=bakkit_test',
            'user' => 'nobody',
            'password' => 'wrong',
        ]]);
        self::assertFalse(self::outcomes($this->diagnostics($config)->serving())['database']);
    }
}
