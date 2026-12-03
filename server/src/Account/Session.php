<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;

/** What a valid session token stands for. */
final readonly class Session
{
    public function __construct(
        public Account $account,
        public string $keyId,
        public Role $role,
        public Scope $scope,
        public int $expiresAt,
    ) {
    }
}
