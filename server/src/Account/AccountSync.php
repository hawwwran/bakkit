<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Clock;
use Bakkit\Server\Database;
use PDO;

/**
 * Brings the `accounts` table in line with the configuration: creates rows
 * for new handles and applies alias changes. Run by the administrator's
 * migration command only; no request creates an account.
 *
 * An account is never dropped here, and a configuration that no longer
 * lists an existing account is refused as a whole. That is what keeps a
 * damaged or emptied configuration from reopening registration or from
 * putting a new implicit owner next to the real accounts.
 */
final class AccountSync
{
    /** @param list<ConfiguredAccount> $configured */
    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly Accounts $accounts,
        private readonly array $configured,
    ) {
    }

    /**
     * Handles that have a row but no configuration entry. Not empty means
     * the configuration and the database do not belong together.
     *
     * @return list<string>
     */
    public function unconfiguredHandles(): array
    {
        $configured = array_map(static fn (ConfiguredAccount $account): string => $account->handle, $this->configured);
        $existing = array_map(static fn (Account $account): string => $account->handle, $this->accounts->all());
        return array_values(array_diff($existing, $configured));
    }

    /**
     * @return array{created: list<string>, renamed: list<string>} handles
     * @throws \RuntimeException when an existing account is not configured
     */
    public function apply(): array
    {
        $this->pdo->beginTransaction();
        try {
            $this->pdo->query('SELECT account_id FROM accounts FOR UPDATE')->fetchAll();
            $missing = $this->unconfiguredHandles();
            if ($missing !== []) {
                throw new \RuntimeException(
                    'accounts exist that the configuration does not list: ' . implode(', ', $missing)
                );
            }
            $existing = [];
            foreach ($this->accounts->all() as $account) {
                $existing[$account->handle] = $account;
            }

            $renamed = [];
            foreach ($this->configured as $entry) {
                $account = $existing[$entry->handle] ?? null;
                if ($account !== null && $account->alias !== $entry->alias) {
                    $renamed[] = $entry;
                }
            }
            // Two passes, so that aliases can be swapped: '~' is not an alias
            // character, a parked name cannot collide with a real one.
            foreach ($renamed as $entry) {
                $this->setAlias($entry->handle, '~' . $entry->handle);
            }
            foreach ($renamed as $entry) {
                $this->setAlias($entry->handle, $entry->alias);
            }

            $created = [];
            foreach ($this->configured as $entry) {
                if (!isset($existing[$entry->handle])) {
                    $this->create($entry);
                    $created[] = $entry->handle;
                }
            }
            $this->pdo->commit();
        } catch (\Throwable $error) {
            $this->pdo->rollBack();
            throw $error;
        }
        return [
            'created' => $created,
            'renamed' => array_map(static fn (ConfiguredAccount $entry): string => $entry->handle, $renamed),
        ];
    }

    private function setAlias(string $handle, string $alias): void
    {
        $this->pdo->prepare('UPDATE accounts SET alias = ?, updated_at = ? WHERE handle = ?')
            ->execute([$alias, $this->now(), $handle]);
    }

    private function create(ConfiguredAccount $entry): void
    {
        $this->pdo->prepare(
            "INSERT INTO accounts (account_id, handle, alias, state, epoch, generation, created_at, updated_at)
             VALUES (?, ?, ?, 'unclaimed', 1, 1, ?, ?)"
        )->execute([random_bytes(16), $entry->handle, $entry->alias, $this->now(), $this->now()]);
    }

    private function now(): string
    {
        return $this->clock->now()->format(Database::TIME_FORMAT);
    }
}
