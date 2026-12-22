<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

/**
 * The accounts the configuration lists, by handle. One it does not list is
 * blocked: no route serves it, and nothing of it begins to be removed, so
 * that its entry can be put back without a loss (ADR 0008, section 1).
 */
final readonly class ListedHandles
{
    /** @var array<string, true> */
    private array $handles;

    /** @param list<ConfiguredAccount> $configured */
    public function __construct(array $configured)
    {
        $this->handles = array_fill_keys(array_map(static fn (ConfiguredAccount $entry): string => $entry->handle, $configured), true);
    }

    public function contains(Account $account): bool
    {
        return isset($this->handles[$account->handle]);
    }

    /**
     * The same as an SQL condition, for a query with a limit: blocked
     * accounts must not fill its batch run after run. A handle needs no
     * quoting, Config has matched it against ConfiguredAccount::HANDLE_PATTERN.
     */
    public function condition(string $column): string
    {
        // PHP turns a numeric key into an int.
        return "$column IN ('" . implode("', '", array_map(strval(...), array_keys($this->handles))) . "')";
    }
}
