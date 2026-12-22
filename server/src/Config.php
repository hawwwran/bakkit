<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use Bakkit\Server\Account\ConfiguredAccount;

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

    /** Requests per minute to the routes that work before authentication. */
    public const DEFAULT_REQUESTS_PER_ADDRESS = 60;
    public const DEFAULT_REQUESTS_TOTAL = 600;
    private const MAX_REQUESTS_PER_MINUTE = 1_000_000;
    private const MAX_ACCOUNTS = 1000;
    /** Below this a server cannot hold one upload batch; above it PHP integers get close to their end. */
    private const MIN_STORAGE_LIMIT_BYTES = 16 * 1024 * 1024;
    private const MAX_STORAGE_LIMIT_BYTES = 1 << 60;

    /** @param non-empty-list<ConfiguredAccount> $accounts */
    private function __construct(
        public readonly string $serverId,
        public readonly string $storageDir,
        public readonly string $databasePath,
        public readonly int $deletionProtectionDays,
        public readonly array $accounts,
        public readonly int $requestsPerAddressPerMinute,
        public readonly int $requestsPerMinute,
        /** Null: no limit but the free space of the disk. */
        public readonly ?int $globalStorageLimitBytes,
        public readonly int $operationalReserveBytes,
        public readonly bool $retentionEnabled,
        public readonly ?string $publishedDir,
        /** False when the file has no `accounts` entry and `accounts` is the implicit owner. */
        public readonly bool $listsAccounts,
    ) {
    }

    /** The 16 bytes behind `srv_...`: the audience of every signature. */
    public function serverIdBytes(): string
    {
        return (string) hex2bin(substr($this->serverId, 4));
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

        // Where the web server publishes the page, as bin/install.php
        // recorded it: what storage and code must stay out of.
        $publishedDir = null;
        if (array_key_exists('published_dir', $values)) {
            $publishedDir = self::string($values, 'published_dir');
            if (!str_starts_with($publishedDir, '/')) {
                throw new ConfigError('published_dir must be an absolute path');
            }
            $publishedDir = '/' . trim($publishedDir, '/');
        }

        $database = $values['database'] ?? null;
        if (!is_array($database) || array_keys($database) !== ['path']) {
            throw new ConfigError('database must be an array with path, the SQLite file');
        }
        $databasePath = self::string($database, 'path', 'database.');
        if (!str_starts_with($databasePath, '/') || str_ends_with($databasePath, '/')) {
            throw new ConfigError('database.path must be the absolute path of a file');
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

        $storage = $values['storage'] ?? null;
        if (!is_array($storage) || array_diff(array_keys($storage), ['global_limit_bytes', 'operational_reserve_bytes']) !== []) {
            throw new ConfigError('storage must be an array with operational_reserve_bytes and optionally global_limit_bytes');
        }
        $globalLimit = isset($storage['global_limit_bytes'])
            ? self::bytes($storage, 'global_limit_bytes', 'storage.', self::MIN_STORAGE_LIMIT_BYTES)
            : null;
        $reserve = self::bytes($storage, 'operational_reserve_bytes', 'storage.', 0);

        return new self(
            $serverId,
            rtrim($storageDir, '/'),
            $databasePath,
            $days,
            self::accounts($values, $globalLimit),
            self::requestLimit($values, 'per_address_per_minute', self::DEFAULT_REQUESTS_PER_ADDRESS),
            self::requestLimit($values, 'total_per_minute', self::DEFAULT_REQUESTS_TOTAL),
            $globalLimit,
            $reserve,
            self::retentionEnabled($values),
            $publishedDir,
            array_key_exists('accounts', $values),
        );
    }

    /**
     * Whether versions leave the normal history by the retention policy.
     * Off unless the configuration says otherwise: the policy's windows are
     * a draft the owner has not confirmed (gate G1), and without it every
     * version stays until someone asks for its removal.
     *
     * @param array<array-key, mixed> $values
     * @throws ConfigError
     */
    private static function retentionEnabled(array $values): bool
    {
        if (!array_key_exists('retention', $values)) {
            return false;
        }
        $retention = $values['retention'];
        if (!is_array($retention) || array_keys($retention) !== ['enabled'] || !is_bool($retention['enabled'])) {
            throw new ConfigError('retention must be an array with the one entry enabled, true or false');
        }
        return $retention['enabled'];
    }

    /**
     * Without an `accounts` entry the server has one account, the implicit
     * owner with the empty alias. Whether a configuration fits the accounts
     * that already exist is checked against the database, not here.
     *
     * @param array<array-key, mixed> $values
     * @return non-empty-list<ConfiguredAccount>
     * @throws ConfigError
     */
    private static function accounts(array $values, ?int $globalLimit): array
    {
        if (!array_key_exists('accounts', $values)) {
            return [new ConfiguredAccount(ConfiguredAccount::IMPLICIT_OWNER_HANDLE, '', true, $globalLimit)];
        }
        $entries = $values['accounts'];
        if (!is_array($entries) || !array_is_list($entries) || $entries === [] || count($entries) > self::MAX_ACCOUNTS) {
            throw new ConfigError('accounts must be a list of 1 to ' . self::MAX_ACCOUNTS . ' entries');
        }
        $accounts = [];
        $aliases = [];
        foreach ($entries as $index => $entry) {
            $where = "accounts[$index].";
            if (!is_array($entry) || array_diff(array_keys($entry), ['handle', 'alias', 'claimable', 'quota_bytes']) !== []) {
                throw new ConfigError("accounts[$index] must be an array with handle, alias and optionally claimable and quota_bytes");
            }
            // Without a quota of its own an account may use what the server has.
            $quota = array_key_exists('quota_bytes', $entry)
                ? self::bytes($entry, 'quota_bytes', $where, 0, $globalLimit ?? self::MAX_STORAGE_LIMIT_BYTES)
                : $globalLimit;
            $handle = self::string($entry, 'handle', $where);
            $alias = self::string($entry, 'alias', $where, allowEmpty: true);
            $claimable = $entry['claimable'] ?? true;
            if (preg_match(ConfiguredAccount::HANDLE_PATTERN, $handle) !== 1) {
                throw new ConfigError($where . 'handle must be 1 to 32 of a-z, 0-9 and _');
            }
            if (preg_match(ConfiguredAccount::ALIAS_PATTERN, $alias) !== 1) {
                throw new ConfigError($where . 'alias must be empty or up to 32 of a-z, 0-9 and -, not starting with -');
            }
            if (!is_bool($claimable)) {
                throw new ConfigError($where . 'claimable must be true or false');
            }
            if (isset($accounts[$handle]) || isset($aliases[$alias])) {
                throw new ConfigError($where . 'handle and alias must each be unique among the accounts');
            }
            $accounts[$handle] = new ConfiguredAccount($handle, $alias, $claimable, $quota);
            $aliases[$alias] = true;
        }
        return array_values($accounts);
    }

    /**
     * @param array<array-key, mixed> $values
     * @throws ConfigError
     */
    private static function bytes(array $values, string $key, string $prefix, int $min, int $max = self::MAX_STORAGE_LIMIT_BYTES): int
    {
        $bytes = $values[$key] ?? null;
        if (!is_int($bytes) || $bytes < $min || $bytes > $max) {
            throw new ConfigError("$prefix$key must be an integer number of bytes from $min to $max");
        }
        return $bytes;
    }

    /**
     * @param array<array-key, mixed> $values
     * @throws ConfigError
     */
    private static function requestLimit(array $values, string $key, int $default): int
    {
        $limits = $values['rate_limits'] ?? [];
        if (!is_array($limits) || array_diff(array_keys($limits), ['per_address_per_minute', 'total_per_minute']) !== []) {
            throw new ConfigError('rate_limits must be an array with per_address_per_minute and total_per_minute');
        }
        $limit = $limits[$key] ?? $default;
        if (!is_int($limit) || $limit < 1 || $limit > self::MAX_REQUESTS_PER_MINUTE) {
            throw new ConfigError("rate_limits.$key must be an integer from 1 to " . self::MAX_REQUESTS_PER_MINUTE);
        }
        return $limit;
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
