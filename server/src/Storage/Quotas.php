<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use Bakkit\Server\Account\Account;
use Bakkit\Server\Config;

/** How much each account may store (ADR 0009, section 5). */
final class Quotas
{
    /** @var array<string, ?int> by account handle */
    private readonly array $bytes;

    public function __construct(Config $config)
    {
        $this->bytes = array_column($config->accounts, 'quotaBytes', 'handle');
    }

    /** Null: no limit. An account that is not in the configuration may store nothing. */
    public function of(Account $account): ?int
    {
        return array_key_exists($account->handle, $this->bytes) ? $this->bytes[$account->handle] : 0;
    }
}
