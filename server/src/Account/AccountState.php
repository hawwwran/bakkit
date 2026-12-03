<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Auth\Operation;

/** Lifecycle of an account (ADR 0008, section 1). */
enum AccountState: string
{
    case Unclaimed = 'unclaimed';
    case Active = 'active';
    case ClosurePending = 'closure_pending';

    public function allows(Operation $operation): bool
    {
        return match ($this) {
            self::Unclaimed => false,
            self::Active => $operation !== Operation::CancelClosure,
            self::ClosurePending => $operation === Operation::CancelClosure
                || $operation === Operation::RevokeDevice,
        };
    }
}
