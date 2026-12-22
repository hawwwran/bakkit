<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Account\ConfiguredAccount;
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
            'database' => ['path' => '/private/bakkit-database/bakkit.sqlite'],
            'deletion_protection_days' => 30,
            'storage' => ['global_limit_bytes' => 100 << 30, 'operational_reserve_bytes' => 2 << 30],
        ];
    }

    public function testValidConfigurationIsAccepted(): void
    {
        $config = Config::fromArray(self::valid());
        self::assertSame('srv_0123456789abcdef0123456789abcdef', $config->serverId);
        self::assertSame('/private/bakkit-data', $config->storageDir);
        self::assertSame('/private/bakkit-database/bakkit.sqlite', $config->databasePath);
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
            'database not an array' => [['database' => '/private/bakkit.sqlite']],
            'a MySQL database' => [['database' => ['dsn' => 'mysql:host=db', 'user' => 'u', 'password' => '']]],
            'database path and more' => [['database' => ['path' => '/private/bakkit.sqlite', 'user' => 'u']]],
            'relative database path' => [['database' => ['path' => 'bakkit.sqlite']]],
            'database path of a directory' => [['database' => ['path' => '/private/database/']]],
        ];
    }

    public function testWithoutAccountsThereIsOneImplicitOwner(): void
    {
        $config = Config::fromArray(self::valid());
        self::assertCount(1, $config->accounts);
        self::assertSame(ConfiguredAccount::IMPLICIT_OWNER_HANDLE, $config->accounts[0]->handle);
        self::assertSame('', $config->accounts[0]->alias);
        self::assertTrue($config->accounts[0]->claimable);
        self::assertSame(60, $config->requestsPerAddressPerMinute);
        self::assertSame(600, $config->requestsPerMinute);
        self::assertSame(hex2bin('0123456789abcdef0123456789abcdef'), $config->serverIdBytes());
        self::assertSame(100 << 30, $config->globalStorageLimitBytes);
        self::assertSame(2 << 30, $config->operationalReserveBytes);
        self::assertSame(100 << 30, $config->accounts[0]->quotaBytes, 'the only account may use what the server has');
    }

    public function testWithoutAGlobalLimitOnlyAnAccountsOwnQuotaLimits(): void
    {
        $config = Config::fromArray([
            'storage' => ['operational_reserve_bytes' => 0],
            'accounts' => [
                ['handle' => 'owner', 'alias' => ''],
                ['handle' => 'karel', 'alias' => 'karel', 'quota_bytes' => 200 << 30],
            ],
        ] + self::valid());
        self::assertNull($config->globalStorageLimitBytes);
        self::assertSame([null, 200 << 30], array_column($config->accounts, 'quotaBytes'));
    }

    public function testAccountsAndRateLimitsAreRead(): void
    {
        $config = Config::fromArray([
            'accounts' => [
                ['handle' => 'owner', 'alias' => 'me'],
                ['handle' => 'karel_2', 'alias' => 'karel-2', 'claimable' => false, 'quota_bytes' => 20 << 30],
            ],
            'rate_limits' => ['per_address_per_minute' => 5],
        ] + self::valid());
        self::assertSame(['owner', 'karel_2'], array_column($config->accounts, 'handle'));
        self::assertSame(['me', 'karel-2'], array_column($config->accounts, 'alias'));
        self::assertSame([true, false], array_column($config->accounts, 'claimable'));
        self::assertSame([100 << 30, 20 << 30], array_column($config->accounts, 'quotaBytes'));
        self::assertSame(5, $config->requestsPerAddressPerMinute);
        self::assertSame(600, $config->requestsPerMinute);
    }

    /**
     * An account entry that is misread could hand an account to the wrong
     * person or drop one, so nothing about it is guessed.
     *
     * @param array<string, mixed> $change
     */
    #[DataProvider('invalidAccountsAndLimits')]
    public function testInvalidAccountsAndRateLimitsAreRejected(array $change): void
    {
        $this->expectException(ConfigError::class);
        Config::fromArray($change + self::valid());
    }

    /** @return array<string, array{array<string, mixed>}> */
    public static function invalidAccountsAndLimits(): array
    {
        $owner = ['handle' => 'owner', 'alias' => ''];
        return [
            'accounts not a list' => [['accounts' => 'owner']],
            'accounts empty' => [['accounts' => []]],
            'accounts keyed by name' => [['accounts' => ['owner' => $owner]]],
            'entry not an array' => [['accounts' => ['owner']]],
            'handle missing' => [['accounts' => [['alias' => '']]]],
            'alias missing' => [['accounts' => [['handle' => 'owner']]]],
            'unknown key' => [['accounts' => [$owner + ['quota' => 5]]]],
            'handle uppercase' => [['accounts' => [['handle' => 'Owner', 'alias' => '']]]],
            'handle with hyphen' => [['accounts' => [['handle' => 'my-owner', 'alias' => '']]]],
            'handle too long' => [['accounts' => [['handle' => str_repeat('a', 33), 'alias' => '']]]],
            'handle with newline' => [['accounts' => [['handle' => "owner\n", 'alias' => '']]]],
            'alias uppercase' => [['accounts' => [['handle' => 'owner', 'alias' => 'Me']]]],
            'alias starting with hyphen' => [['accounts' => [['handle' => 'owner', 'alias' => '-me']]]],
            'alias with underscore' => [['accounts' => [['handle' => 'owner', 'alias' => 'my_name']]]],
            'alias too long' => [['accounts' => [['handle' => 'owner', 'alias' => str_repeat('a', 33)]]]],
            'alias not a string' => [['accounts' => [['handle' => 'owner', 'alias' => null]]]],
            'claimable not a boolean' => [['accounts' => [$owner + ['claimable' => 1]]]],
            'handle twice' => [['accounts' => [$owner, ['handle' => 'owner', 'alias' => 'second']]]],
            'alias twice' => [['accounts' => [$owner, ['handle' => 'second', 'alias' => '']]]],
            'quota as string' => [['accounts' => [$owner + ['quota_bytes' => '1000']]]],
            'quota negative' => [['accounts' => [$owner + ['quota_bytes' => -1]]]],
            'quota above the server limit' => [['accounts' => [$owner + ['quota_bytes' => (100 << 30) + 1]]]],
            'storage not an array' => [['storage' => 100 << 30]],
            'storage without reserve' => [['storage' => ['global_limit_bytes' => 100 << 30]]],
            'storage unknown key' => [['storage' => ['global_limit_bytes' => 1 << 30, 'operational_reserve_bytes' => 0, 'path' => '/x']]],
            'storage limit too small' => [['storage' => ['global_limit_bytes' => 1024, 'operational_reserve_bytes' => 0]]],
            'storage limit as float' => [['storage' => ['global_limit_bytes' => 1e12, 'operational_reserve_bytes' => 0]]],
            'storage reserve negative' => [['storage' => ['global_limit_bytes' => 1 << 30, 'operational_reserve_bytes' => -1]]],
            'rate limits not an array' => [['rate_limits' => 60]],
            'rate limit unknown key' => [['rate_limits' => ['per_minute' => 60]]],
            'rate limit zero' => [['rate_limits' => ['per_address_per_minute' => 0]]],
            'rate limit as string' => [['rate_limits' => ['total_per_minute' => '600']]],
            'rate limit too large' => [['rate_limits' => ['total_per_minute' => 1_000_001]]],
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
        return [['server_id'], ['storage_dir'], ['database'], ['deletion_protection_days'], ['storage']];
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
