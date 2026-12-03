<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class ConfigTest extends TestCase
{
    /** @return array<string, mixed> */
    private static function valid(): array
    {
        return [
            'server_id' => 'srv_0123456789abcdef0123456789abcdef',
            'storage_dir' => '/private/bakkit-data/',
            'database' => ['dsn' => 'mysql:host=db;dbname=bakkit', 'user' => 'bakkit', 'password' => ''],
            'deletion_protection_days' => 30,
        ];
    }

    public function testValidConfigurationIsAccepted(): void
    {
        $config = Config::fromArray(self::valid());
        self::assertSame('srv_0123456789abcdef0123456789abcdef', $config->serverId);
        self::assertSame('/private/bakkit-data', $config->storageDir);
        self::assertSame('mysql:host=db;dbname=bakkit', $config->databaseDsn);
        self::assertSame('bakkit', $config->databaseUser);
        self::assertSame('', $config->databasePassword);
        self::assertSame(30, $config->deletionProtectionDays);
    }

    /** D07: the delay is an administrator choice within 14 to 30 days, nothing else. */
    #[DataProvider('deletionProtectionDays')]
    public function testDeletionProtectionDaysRange(mixed $days, bool $accepted): void
    {
        if (!$accepted) {
            $this->expectException(ConfigError::class);
        }
        $config = Config::fromArray(['deletion_protection_days' => $days] + self::valid());
        self::assertSame($days, $config->deletionProtectionDays);
    }

    /** @return array<string, array{mixed, bool}> */
    public static function deletionProtectionDays(): array
    {
        return [
            'zero' => [0, false],
            'negative' => [-30, false],
            'below minimum' => [13, false],
            'minimum' => [14, true],
            'inside' => [21, true],
            'maximum' => [30, true],
            'above maximum' => [31, false],
            'numeric string' => ['30', false],
            'float' => [30.0, false],
            'null' => [null, false],
        ];
    }

    /**
     * @param array<string, mixed> $change
     */
    #[DataProvider('invalidValues')]
    public function testInvalidValuesAreRejected(array $change): void
    {
        $this->expectException(ConfigError::class);
        Config::fromArray($change + self::valid());
    }

    /** @return array<string, array{array<string, mixed>}> */
    public static function invalidValues(): array
    {
        return [
            'server_id too short' => [['server_id' => 'srv_abc']],
            'server_id uppercase' => [['server_id' => 'srv_0123456789ABCDEF0123456789ABCDEF']],
            'server_id trailing newline' => [['server_id' => "srv_0123456789abcdef0123456789abcdef\n"]],
            'server_id not a string' => [['server_id' => 5]],
            'relative storage_dir' => [['storage_dir' => 'data']],
            'empty storage_dir' => [['storage_dir' => '']],
            'database not an array' => [['database' => 'mysql:host=db']],
            'sqlite dsn' => [['database' => ['dsn' => 'sqlite:/tmp/x', 'user' => 'u', 'password' => '']]],
            'missing database user' => [['database' => ['dsn' => 'mysql:host=db', 'password' => '']]],
            'missing database password' => [['database' => ['dsn' => 'mysql:host=db', 'user' => 'u']]],
        ];
    }

    #[DataProvider('requiredKeys')]
    public function testMissingKeyIsRejected(string $key): void
    {
        $values = self::valid();
        unset($values[$key]);
        $this->expectException(ConfigError::class);
        Config::fromArray($values);
    }

    /** @return list<array{string}> */
    public static function requiredKeys(): array
    {
        return [['server_id'], ['storage_dir'], ['database'], ['deletion_protection_days']];
    }

    public function testMissingFileIsRejected(): void
    {
        $this->expectException(ConfigError::class);
        Config::fromFile('/nonexistent/bakkit/config.php');
    }

    public function testFileThatDoesNotReturnAnArrayIsRejected(): void
    {
        $file = tempnam(sys_get_temp_dir(), 'bakkit-config-');
        file_put_contents($file, '<?php return "not an array";');
        try {
            $this->expectException(ConfigError::class);
            Config::fromFile($file);
        } finally {
            unlink($file);
        }
    }

    public function testFileWithSyntaxErrorIsRejected(): void
    {
        $file = tempnam(sys_get_temp_dir(), 'bakkit-config-');
        file_put_contents($file, '<?php return [;');
        try {
            $this->expectException(ConfigError::class);
            Config::fromFile($file);
        } finally {
            unlink($file);
        }
    }
}
