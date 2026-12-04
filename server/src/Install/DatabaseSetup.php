<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Install;

use Bakkit\Server\Account\Services;
use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\Database;
use Bakkit\Server\Migrator;
use Bakkit\Server\ServerState;
use PDO;

/**
 * What bin/migrate.php and bin/install.php both do to the database: apply
 * the migrations, bind the database to the configured server_id, and bring
 * the accounts in line with the configuration. Safe to run again at any
 * time; it never removes an account.
 */
final class DatabaseSetup
{
    private readonly PDO $pdo;

    /** @throws \PDOException */
    public function __construct(
        private readonly Config $config,
        private readonly Clock $clock,
        private readonly string $serverDir,
    ) {
        $this->pdo = Database::connect($config);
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
     * account missing from the configuration is left as it is.
     *
     * @return list<string> one line per account changed
     */
    public function syncAccounts(): array
    {
        $accounts = (new Services($this->pdo, $this->clock, $this->config))->sync->apply();
        $lines = [];
        foreach (['created' => 'created account', 'renamed' => 'changed the alias of account'] as $change => $label) {
            foreach ($accounts[$change] as $handle) {
                $lines[] = $label . ' ' . $handle;
            }
        }
        return $lines;
    }
}
