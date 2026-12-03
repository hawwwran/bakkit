<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Auth\Role;

/** One row of `account_keys`. */
final readonly class Key
{
    public function __construct(
        public string $repositoryId,
        public string $keyId,
        public Role $role,
        public string $publicKey,
        public bool $active,
        public string $createdAt,
    ) {
    }
}
