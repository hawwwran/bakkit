<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Clock;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Database;
use PDO;

/**
 * Brings the `accounts` table in line with the configuration: creates rows
 * for new handles and applies alias changes. Run by cron, the installer and
 * the administrator's migration command; no API request creates an account.
 *
 * An account is never dropped here: one the configuration no longer lists
 * is blocked (ListedHandles) and keeps its row and its alias. A
 * configuration that lost its `accounts` entry is refused as a whole, and
 * nobody else gets the alias of a blocked account. That is what keeps a
 * damaged configuration from reopening registration or from putting a new
 * implicit owner next to the real accounts.
 */
final class AccountSync
{
    /** @param list<ConfiguredAccount> $configured */
    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly Accounts $accounts,
        private readonly ListedHandles $listed,
        private readonly array $configured,
        private readonly bool $listsAccounts,
    ) {
    }

    /**
     * Accounts that have a row but no configuration entry.
     *
     * @return list<string> handles
     */
    public function blockedHandles(): array
    {
        return array_map(static fn (Account $account): string => $account->handle, $this->blocked());
    }

    /**
     * A configuration without an `accounts` entry fits a server that has
     * the implicit owner and nobody else. Next to other accounts, or an
     * owner with a name, it has lost its list: serving would pretend the
     * server had a fresh owner, or take the owner's name and quota away.
     *
     * @throws ConfigError
     */
    public function assertListNotLost(): void
    {
        if ($this->listsAccounts) {
            return;
        }
        $listedOnce = [];
        foreach ($this->accounts->all() as $account) {
            if (!$this->listed->contains($account) || $account->alias !== '') {
                $listedOnce[] = $account->handle;
            }
        }
        if ($listedOnce !== []) {
            throw new ConfigError('the configuration has no accounts entry, and these accounts exist: ' . implode(', ', $listedOnce));
        }
    }

    /**
     * @return array{created: list<string>, renamed: list<string>} handles
     * @throws ConfigError when the configuration cannot be applied; nothing is changed then
     */
    public function apply(): array
    {
        $this->pdo->beginTransaction();
        try {
            $this->assertListNotLost();
            $this->assertNoAliasOfABlockedAccount();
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
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }
        return [
            'created' => $created,
            'renamed' => array_map(static fn (ConfiguredAccount $entry): string => $entry->handle, $renamed),
        ];
    }

    /** @throws ConfigError */
    private function assertNoAliasOfABlockedAccount(): void
    {
        $wanted = array_map(static fn (ConfiguredAccount $entry): string => $entry->alias, $this->configured);
        foreach ($this->blocked() as $account) {
            if (in_array($account->alias, $wanted, true)) {
                throw new ConfigError(sprintf(
                    'the alias "%s" belongs to the account %s, which accounts does not list: put its entry back, with another alias if this one is to be given away',
                    $account->alias,
                    $account->handle,
                ));
            }
        }
    }

    /** @return list<Account> */
    private function blocked(): array
    {
        return array_values(array_filter(
            $this->accounts->all(),
            fn (Account $account): bool => !$this->listed->contains($account),
        ));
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
