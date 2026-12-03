<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Auth\Operation;

/** Lifecycle of an account (ADR 0008, section 1; ADR 0010, section 6). */
enum AccountState: string
{
    case Unclaimed = 'unclaimed';
    case Active = 'active';
    case ClosurePending = 'closure_pending';
    /** The closure delay is over and the data is being removed. Nothing brings it back. */
    case Purging = 'purging';
    /** Nothing is left but this row. Only the administrator makes it claimable again. */
    case Closed = 'closed';

    /** The error code that refuses the operation in this state, null when it may run. */
    public function refusal(Operation $operation): ?string
    {
        $allowed = match ($this) {
            self::Active => $operation !== Operation::CancelClosure,
            // Recalling a version does not undo a closure: the owner cancels the closure first.
            self::ClosurePending => $operation === Operation::CancelClosure || $operation === Operation::RevokeDevice,
            self::Unclaimed, self::Purging, self::Closed => false,
        };
        if ($allowed) {
            return null;
        }
        $begun = $this === self::Purging || $this === self::Closed;
        return $begun && $operation === Operation::CancelClosure ? 'TOO_LATE' : 'ACCOUNT_STATE_FORBIDS';
    }
}
