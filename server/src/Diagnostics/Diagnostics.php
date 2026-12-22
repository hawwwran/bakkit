<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Diagnostics;

use Bakkit\Server\Account\Services;
use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Cron;
use Bakkit\Server\Database;
use Bakkit\Server\Ed25519SelfTest;
use Bakkit\Server\Lifecycle\ClockGuard;
use Bakkit\Server\Migrator;
use Bakkit\Server\Paths;
use Bakkit\Server\ServerState;
use Bakkit\Server\Storage\ObjectStore;
use Bakkit\Server\Storage\Uploads;

/**
 * Checks that the hosting can actually run the server: each one does the
 * thing it reports on (verifies a signature, writes a file, queries SQL)
 * instead of only looking for a function or a directory.
 *
 * The public health endpoint reduces this to a yes or no; the details go to
 * the administrator through `bin/doctor.php` only.
 */
final class Diagnostics
{
    public const MIN_PHP_VERSION = '8.5.0';
    /** The detail of the cron check before the first run of cron. */
    public const CRON_NEVER_RAN = 'cron has never run';

    public function __construct(
        private readonly Config $config,
        private readonly Clock $clock,
        private readonly string $serverDir,
    ) {
    }

    /**
     * What a request needs to be served. Cron is left out on purpose: a
     * stopped cron delays maintenance but does not make backups unreadable.
     * Anyone can call the health endpoint in a loop, so nothing here writes
     * to storage; the write probe is the administrator's.
     *
     * @return list<Check>
     */
    public function serving(): array
    {
        $checks = [$this->phpVersion(), $this->ed25519(), $this->requestBody(), $this->storage(probeWrite: false)];
        array_push($checks, ...$this->database(includeCron: false));
        return $checks;
    }

    /** @return list<Check> everything, for the administrator */
    public function all(): array
    {
        $checks = [$this->phpVersion(), $this->ed25519(), $this->requestBody(), $this->privateCode(), $this->storage(probeWrite: true)];
        array_push($checks, ...$this->database(includeCron: true));
        return $checks;
    }

    private function phpVersion(): Check
    {
        return new Check(
            'php-version',
            version_compare(PHP_VERSION, self::MIN_PHP_VERSION, '>='),
            'PHP ' . PHP_VERSION . ' (' . PHP_SAPI . '), minimum ' . self::MIN_PHP_VERSION,
        );
    }

    private function ed25519(): Check
    {
        $failure = Ed25519SelfTest::failure();
        return new Check(
            'ed25519-verification',
            $failure === null,
            $failure ?? 'RFC 8032 vectors verify and altered inputs are rejected (libsodium '
                . SODIUM_LIBRARY_VERSION . ')',
        );
    }

    /**
     * PHP hands a larger body to the application as an empty one. The value
     * is the one of the SAPI that runs the check: the health route sees the
     * web server's, the doctor the command line's.
     */
    private function requestBody(): Check
    {
        $name = 'request-body';
        $limit = ini_parse_quantity((string) ini_get('post_max_size'));
        if ($limit !== 0 && $limit < Uploads::MAX_OBJECT_BYTES) {
            return new Check($name, false, 'post_max_size is below the largest object, ' . Uploads::MAX_OBJECT_BYTES . ' bytes');
        }
        return new Check($name, true, 'post_max_size admits the largest object');
    }

    /**
     * Storage must be outside the directory the web server publishes, its
     * staging/ and objects/ on one filesystem, and a file must survive the
     * write, sync and rename sequence uploads use.
     */
    private function storage(bool $probeWrite): Check
    {
        $name = 'private-storage';
        $dir = realpath($this->config->storageDir);
        if ($dir === false || !is_dir($dir)) {
            return new Check($name, false, 'storage_dir does not exist: ' . $this->config->storageDir);
        }
        $published = $this->publishedDir();
        if ($published === null) {
            return new Check($name, false, 'the published directory does not exist: ' . $this->publishedDirAsGiven());
        }
        if (Paths::isWithin($dir, $published)) {
            return new Check($name, false, 'storage_dir is inside the published directory');
        }
        if (!(new ObjectStore($dir))->onOneFilesystem()) {
            return new Check($name, false, 'staging/ and objects/ of storage_dir are not on one filesystem: an object is published by renaming it');
        }
        if (!$probeWrite) {
            return is_writable($dir)
                ? new Check($name, true, 'outside the published directory and writable')
                : new Check($name, false, 'storage_dir is not writable');
        }
        // The steps an object takes when it is published (ADR 0009, section 4).
        $temporary = $dir . '/.doctor-' . bin2hex(random_bytes(8)) . '.tmp';
        $final = substr($temporary, 0, -4);
        try {
            $handle = @fopen($temporary, 'xb');
            if ($handle === false) {
                return new Check($name, false, 'cannot create a file in storage_dir');
            }
            $written = fwrite($handle, 'bakkit') === 6 && fflush($handle) && fsync($handle);
            fclose($handle);
            if (!$written || !@rename($temporary, $final) || @file_get_contents($final) !== 'bakkit') {
                return new Check($name, false, 'write, sync, rename or read-back failed in storage_dir');
            }
        } finally {
            @unlink($temporary);
            @unlink($final);
        }
        return new Check($name, true, 'outside the published directory; write, sync, rename and read-back work');
    }

    /** The release's source, configuration example and tools are not for the web server to hand out. */
    private function privateCode(): Check
    {
        $name = 'private-code';
        $published = $this->publishedDir();
        $release = realpath($this->serverDir);
        if ($published === null || $release === false) {
            return new Check($name, false, 'the published directory does not exist: ' . $this->publishedDirAsGiven());
        }
        if (Paths::isWithin($release, $published)) {
            return new Check($name, false, 'the release ' . $release . ' is inside the published directory');
        }
        $assumed = $this->config->publishedDir === null
            ? ' (config.php has no published_dir: the release\'s own public/, as in development)'
            : '';
        return new Check($name, true, 'the release is outside the published directory ' . $published . $assumed);
    }

    /** As bin/install.php recorded it; without it, the release's own public/ as in development. */
    private function publishedDir(): ?string
    {
        $published = realpath($this->publishedDirAsGiven());
        return $published === false ? null : $published;
    }

    private function publishedDirAsGiven(): string
    {
        return $this->config->publishedDir ?? $this->serverDir . '/public';
    }

    /** @return list<Check> */
    private function database(bool $includeCron): array
    {
        try {
            $pdo = Database::connect($this->config);
        } catch (\PDOException $error) {
            return [new Check('database', false, 'cannot connect: ' . $error->getMessage())];
        }
        $version = (string) $pdo->query('SELECT sqlite_version()')->fetchColumn();
        $journal = (string) $pdo->query('PRAGMA journal_mode')->fetchColumn();
        $directory = realpath(dirname($this->config->databasePath));
        $published = $this->publishedDir();
        $checks = [match (true) {
            version_compare($version, Database::MIN_SQLITE_VERSION, '<') => new Check(
                'database', false, "SQLite $version is older than " . Database::MIN_SQLITE_VERSION,
            ),
            $journal !== 'wal' => new Check('database', false, "SQLite $version keeps a $journal journal, not a write-ahead log"),
            $directory === false => new Check(
                'database', false, 'the directory of ' . $this->config->databasePath . ' cannot be resolved',
            ),
            // A published directory that does not resolve is reported by the checks of the published directory.
            $published !== null && Paths::isWithin($directory, $published) => new Check(
                'database', false, 'the database is not outside the published directory: ' . $this->config->databasePath,
            ),
            default => new Check('database', true, "SQLite $version with a write-ahead log, outside the published directory"),
        }];

        $migrator = new Migrator($pdo, $this->clock, $this->serverDir . '/migrations');
        $current = $migrator->currentVersion();
        $latest = $migrator->latestVersion();
        $checks[] = new Check('schema', $current === $latest, "schema version $current, code expects $latest");
        if ($current !== $latest) {
            return $checks;
        }

        $state = new ServerState($pdo, $this->clock);
        $storedId = $state->get(ServerState::SERVER_ID);
        $checks[] = new Check(
            'server-identity',
            $storedId === $this->config->serverId,
            $storedId === null
                ? 'database is not initialized for this server; run bin/migrate.php'
                : ($storedId === $this->config->serverId
                    ? 'configured server_id matches the database'
                    : 'configured server_id differs from the one this database was initialized with'),
        );

        // Account routes refuse to work in this state; health and the
        // administrator's report must say so as well.
        $sync = (new Services($pdo, $this->clock, $this->config))->sync;
        $blocked = $sync->blockedHandles();
        try {
            $sync->assertListNotLost();
            $checks[] = new Check('accounts', true, $blocked === []
                ? 'every existing account is listed in the configuration'
                : 'blocked, because the configuration does not list them: ' . implode(', ', $blocked));
        } catch (ConfigError $error) {
            $checks[] = new Check('accounts', false, $error->getMessage());
        }

        if ($includeCron) {
            $age = (new Cron($state, $this->clock, $this->config->serverId))->heartbeatAgeSeconds();
            $checks[] = new Check(
                'cron',
                $age !== null && $age <= Cron::MAX_HEARTBEAT_AGE_SECONDS,
                $age === null ? self::CRON_NEVER_RAN : "last cron run $age s ago",
            );
            // Nothing is unreadable while removal is stopped, so health
            // does not report it; storage fills up until someone looks.
            $suspended = (new ClockGuard($state, $this->clock))->suspended();
            $checks[] = new Check(
                'removal',
                $suspended === null,
                $suspended === null
                    ? 'retention and delayed removal run'
                    : "stopped: $suspended; check the host's date, then run bin/admin.php accept-clock --yes"
                        . ' (without a shell: upload it as admin-request)',
            );
        }
        return $checks;
    }
}
