<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

/**
 * Validated server configuration.
 *
 * Every rule that bounds server policy lives here, so no other code can run
 * with an out-of-range value: an invalid file fails the whole request instead
 * of falling back to a default.
 */
final class Config
{
    /** Administrator range for the deletion-protection delay, in days. */
    public const MIN_DELETION_PROTECTION_DAYS = 14;
    public const MAX_DELETION_PROTECTION_DAYS = 30;

    private function __construct(
        public readonly string $serverId,
        public readonly string $storageDir,
        public readonly string $databaseDsn,
        public readonly string $databaseUser,
        #[\SensitiveParameter] public readonly string $databasePassword,
        public readonly int $deletionProtectionDays,
    ) {
    }

    /** @throws ConfigError */
    public static function fromFile(string $path): self
    {
        if (!is_file($path) || !is_readable($path)) {
            throw new ConfigError('configuration file is missing or unreadable');
        }
        try {
            $values = require $path;
        } catch (\Throwable $error) {
            throw new ConfigError('configuration file cannot be loaded: ' . $error->getMessage());
        }
        if (!is_array($values)) {
            throw new ConfigError('configuration file must return an array');
        }
        return self::fromArray($values);
    }

    /**
     * @param array<array-key, mixed> $values
     * @throws ConfigError
     */
    public static function fromArray(array $values): self
    {
        $serverId = self::string($values, 'server_id');
        if (preg_match('/\Asrv_[0-9a-f]{32}\z/', $serverId) !== 1) {
            throw new ConfigError('server_id must be "srv_" followed by 32 lowercase hex digits');
        }

        $storageDir = self::string($values, 'storage_dir');
        if (!str_starts_with($storageDir, '/')) {
            throw new ConfigError('storage_dir must be an absolute path');
        }

        $database = $values['database'] ?? null;
        if (!is_array($database)) {
            throw new ConfigError('database must be an array with dsn, user and password');
        }
        $dsn = self::string($database, 'dsn', 'database.');
        if (!str_starts_with($dsn, 'mysql:')) {
            throw new ConfigError('database.dsn must be a mysql: DSN (MySQL or MariaDB with InnoDB)');
        }

        $days = $values['deletion_protection_days'] ?? null;
        if (!is_int($days)) {
            throw new ConfigError('deletion_protection_days must be an integer');
        }
        if ($days < self::MIN_DELETION_PROTECTION_DAYS || $days > self::MAX_DELETION_PROTECTION_DAYS) {
            throw new ConfigError(sprintf(
                'deletion_protection_days must be between %d and %d',
                self::MIN_DELETION_PROTECTION_DAYS,
                self::MAX_DELETION_PROTECTION_DAYS,
            ));
        }

        return new self(
            $serverId,
            rtrim($storageDir, '/'),
            $dsn,
            self::string($database, 'user', 'database.'),
            self::string($database, 'password', 'database.', allowEmpty: true),
            $days,
        );
    }

    /**
     * @param array<array-key, mixed> $values
     * @throws ConfigError
     */
    private static function string(array $values, string $key, string $prefix = '', bool $allowEmpty = false): string
    {
        $value = $values[$key] ?? null;
        if (!is_string($value) || (!$allowEmpty && $value === '')) {
            throw new ConfigError($prefix . $key . ' must be a ' . ($allowEmpty ? '' : 'non-empty ') . 'string');
        }
        return $value;
    }
}
