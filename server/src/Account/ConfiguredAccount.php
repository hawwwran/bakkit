<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

/** One permitted account as the administrator configured it. */
final readonly class ConfiguredAccount
{
    /** The single account of a server whose configuration lists none. */
    public const IMPLICIT_OWNER_HANDLE = 'owner';

    public const HANDLE_PATTERN = '/\A[a-z0-9_]{1,32}\z/';
    public const ALIAS_PATTERN = '/\A(?:[a-z0-9][a-z0-9-]{0,31})?\z/';

    public function __construct(
        public string $handle,
        public string $alias,
        public bool $claimable,
        /** Most the account's stored and reserved objects may be charged (ADR 0009, section 5); null: no limit. */
        public ?int $quotaBytes,
    ) {
    }
}
