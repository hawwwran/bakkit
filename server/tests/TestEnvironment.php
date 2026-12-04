<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests;

use Bakkit\Server\Config;
use Bakkit\Server\Database;
use PDO;

/**
 * A throwaway SQLite database and storage directory for each test.
 */
final class TestEnvironment
{
    public const SERVER_ID = 'srv_7e570000000000000000000000007e57';

    /** The database of the running test, from freshDatabase(). */
    private static ?string $databasePath = null;

    /** @param array<string, mixed> $overrides */
    public static function config(string $storageDir, array $overrides = []): Config
    {
        return Config::fromArray($overrides + [
            'server_id' => self::SERVER_ID,
            'storage_dir' => $storageDir,
            // A test that opens no database needs no real path.
            'database' => ['path' => self::$databasePath ?? '/nonexistent/bakkit-test.sqlite'],
            'deletion_protection_days' => 30,
            'storage' => ['global_limit_bytes' => 1 << 30, 'operational_reserve_bytes' => 0],
        ]);
    }

    /**
     * Creates an empty database in `$dir`, a directory of temporaryDirectory(),
     * which config() uses from now on, and connects to it.
     */
    public static function freshDatabase(string $dir): PDO
    {
        if (!str_starts_with($dir, sys_get_temp_dir() . '/bakkit-test-')) {
            throw new \LogicException("refusing a database in \"$dir\": not a test directory");
        }
        self::$databasePath = $dir . '/bakkit.sqlite';
        return Database::connect(self::config($dir), create: true);
    }

    public static function forgetDatabase(): void
    {
        self::$databasePath = null;
    }

    public static function temporaryDirectory(): string
    {
        $dir = sys_get_temp_dir() . '/bakkit-test-' . bin2hex(random_bytes(8));
        mkdir($dir, 0700);
        return $dir;
    }

    public static function removeDirectory(string $dir): void
    {
        if (!str_starts_with($dir, sys_get_temp_dir() . '/bakkit-test-')) {
            throw new \LogicException("refusing to remove \"$dir\": not a test directory");
        }
        foreach (scandir($dir) ?: [] as $entry) {
            if ($entry !== '.' && $entry !== '..') {
                $path = $dir . '/' . $entry;
                is_dir($path) && !is_link($path) ? self::removeDirectory($path) : unlink($path);
            }
        }
        rmdir($dir);
    }
}
