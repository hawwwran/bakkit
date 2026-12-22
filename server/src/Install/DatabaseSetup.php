<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Install;

use Bakkit\Server\Account\Services;
use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Database;
use Bakkit\Server\Migrator;
use Bakkit\Server\ServerState;
use Bakkit\Server\Storage\ObjectStore;
use PDO;

/**
 * What bin/migrate.php and bin/install.php both do to the database: create
 * it when it is missing beside empty storage, apply the migrations, bind it
 * to the configured server_id, and bring the accounts in line with the
 * configuration. Safe to run again at any time; it never removes an account.
 */
final class DatabaseSetup
{
    private readonly PDO $pdo;

    /**
     * @throws \PDOException
     * @throws \RuntimeException when the database is missing and storage holds objects
     */
    public function __construct(
        private readonly Config $config,
        private readonly Clock $clock,
        private readonly string $serverDir,
    ) {
        $missing = !is_file($config->databasePath);
        if ($missing && (new ObjectStore($config->storageDir))->holdsObjects()) {
            throw new \RuntimeException($config->databasePath . ' does not exist, and storage_dir holds objects'
                . ' that a new database would not know: restore the database or correct database.path');
        }
        $this->pdo = Database::connect($config, create: true);
        // SQLite gives the write-ahead log and its index the mode of the database
        // file. Every run sees to it: one that stopped after creating the file did not.
        clearstatcache(true, $config->databasePath);
        if ((fileperms($config->databasePath) & 0777) !== 0600 && !@chmod($config->databasePath, 0600)) {
            throw new \RuntimeException('cannot make ' . $config->databasePath . ' readable by its owner only');
        }
    }

    /**
     * @return string what was applied and the version now
     * @throws \RuntimeException when the migration fails or the database
     *         belongs to another server_id
     */
    public function migrate(): string
    {
        $migrator = new Migrator($this->pdo, $this->clock, $this->serverDir . '/migrations');
        $applied = $migrator->migrate();
        $storedId = (new ServerState($this->pdo, $this->clock))->setOnce(ServerState::SERVER_ID, $this->config->serverId);
        if ($storedId !== $this->config->serverId) {
            // This configuration and this database do not belong together;
            // serving would mix two servers' state.
            throw new \RuntimeException('this database was initialized for another server_id');
        }
        return ($applied === [] ? 'schema is up to date' : 'applied migrations: ' . implode(', ', $applied))
            . ' (version ' . $migrator->currentVersion() . ')';
    }

    /**
     * New handles get an unclaimed account, changed aliases are applied. An
     * account missing from the configuration is blocked and left as it is.
     *
     * @return list<string> one line per account changed or blocked
     * @throws ConfigError when the accounts cannot be applied; nothing is changed then
     */
    public function syncAccounts(): array
    {
        $sync = (new Services($this->pdo, $this->clock, $this->config))->sync;
        $accounts = $sync->apply();
        $lines = [];
        foreach (['created' => 'created account', 'renamed' => 'changed the alias of account'] as $change => $label) {
            foreach ($accounts[$change] as $handle) {
                $lines[] = $label . ' ' . $handle;
            }
        }
        foreach ($sync->blockedHandles() as $handle) {
            $lines[] = "account $handle is blocked: accounts does not list it; its data is kept";
        }
        return $lines;
    }
}
