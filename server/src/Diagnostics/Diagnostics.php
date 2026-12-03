<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Diagnostics;

use Bakkit\Server\Account\Services;
use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\Cron;
use Bakkit\Server\Database;
use Bakkit\Server\Ed25519SelfTest;
use Bakkit\Server\Migrator;
use Bakkit\Server\ServerState;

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
        $checks = [$this->phpVersion(), $this->ed25519(), $this->storage(probeWrite: false)];
        array_push($checks, ...$this->database(includeCron: false));
        return $checks;
    }

    /** @return list<Check> everything, for the administrator */
    public function all(): array
    {
        $checks = [$this->phpVersion(), $this->ed25519(), $this->storage(probeWrite: true)];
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
     * Storage must be outside the directory the web server publishes, and a
     * file must survive the write, sync and rename sequence uploads will use.
     */
    private function storage(bool $probeWrite): Check
    {
        $name = 'private-storage';
        $dir = realpath($this->config->storageDir);
        if ($dir === false || !is_dir($dir)) {
            return new Check($name, false, 'storage_dir does not exist: ' . $this->config->storageDir);
        }
        $webroot = realpath($this->serverDir . '/public');
        if ($webroot !== false && ($dir === $webroot || str_starts_with($dir . '/', $webroot . '/'))) {
            return new Check($name, false, 'storage_dir is inside the published directory');
        }
        if (!$probeWrite) {
            return is_writable($dir)
                ? new Check($name, true, 'outside the published directory and writable')
                : new Check($name, false, 'storage_dir is not writable');
        }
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

    /** @return list<Check> */
    private function database(bool $includeCron): array
    {
        try {
            $pdo = Database::connect($this->config);
        } catch (\PDOException $error) {
            return [new Check('database', false, 'cannot connect: ' . $error->getMessage())];
        }
        $version = (string) $pdo->query('SELECT VERSION()')->fetchColumn();
        $innodb = $pdo->query("SELECT SUPPORT FROM information_schema.ENGINES WHERE ENGINE = 'InnoDB'")->fetchColumn();
        $checks = [new Check(
            'database',
            in_array($innodb, ['YES', 'DEFAULT'], true),
            "server $version, InnoDB support: " . ($innodb === false ? 'none' : $innodb),
        )];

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
        $unlisted = (new Services($pdo, $this->clock, $this->config))->sync->unconfiguredHandles();
        $checks[] = new Check(
            'accounts',
            $unlisted === [],
            $unlisted === []
                ? 'every existing account is listed in the configuration'
                : 'accounts exist that the configuration does not list: ' . implode(', ', $unlisted),
        );

        if ($includeCron) {
            $age = (new Cron($state, $this->clock, $this->config->serverId))->heartbeatAgeSeconds();
            $checks[] = new Check(
                'cron',
                $age !== null && $age <= Cron::MAX_HEARTBEAT_AGE_SECONDS,
                $age === null ? 'cron has never run' : "last cron run $age s ago",
            );
        }
        return $checks;
    }
}
