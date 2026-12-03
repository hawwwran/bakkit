<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests;

use Bakkit\Server\Config;
use Bakkit\Server\Database;
use PDO;

/**
 * The real MariaDB test database and a throwaway storage directory.
 *
 * Integration tests run against `bakkit_test`, never the development
 * database; the name is checked before anything is dropped.
 */
final class TestEnvironment
{
    public const SERVER_ID = 'srv_7e570000000000000000000000007e57';

    /** @param array<string, mixed> $overrides */
    public static function config(string $storageDir, array $overrides = []): Config
    {
        return Config::fromArray($overrides + [
            'server_id' => self::SERVER_ID,
            'storage_dir' => $storageDir,
            'database' => [
                'dsn' => self::env('BAKKIT_TEST_DSN'),
                'user' => self::env('BAKKIT_TEST_DB_USER'),
                'password' => self::env('BAKKIT_TEST_DB_PASSWORD'),
            ],
            'deletion_protection_days' => 30,
            'storage' => ['global_limit_bytes' => 1 << 30, 'operational_reserve_bytes' => 0],
        ]);
    }

    /** A connection to an emptied test database. */
    public static function emptyDatabase(Config $config): PDO
    {
        $pdo = Database::connect($config);
        $name = (string) $pdo->query('SELECT DATABASE()')->fetchColumn();
        if (!str_ends_with($name, '_test')) {
            throw new \LogicException("refusing to empty database \"$name\": not a test database");
        }
        foreach ($pdo->query('SHOW TABLES')->fetchAll(PDO::FETCH_COLUMN) as $table) {
            $pdo->exec('DROP TABLE `' . str_replace('`', '``', (string) $table) . '`');
        }
        return $pdo;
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

    private static function env(string $name): string
    {
        $value = getenv($name);
        if ($value === false) {
            // A missing database is a broken test environment, not a reason to skip.
            throw new \RuntimeException("environment variable $name is not set");
        }
        return $value;
    }
}
