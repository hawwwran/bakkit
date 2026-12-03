<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

/** Why a version is on its way out (ADR 0010, section 3). */
enum Reason: int
{
    /** The retention policy no longer counts it to the normal history. */
    case Retention = 1;
    /** The same, for a file whose latest version is a deletion. */
    case SourceDeleted = 2;
    /** The owner asked for its removal. */
    case Requested = 3;
    /** The owner released a hold and the policy does not keep it. */
    case Released = 4;

    public function label(): string
    {
        return match ($this) {
            self::Retention => 'retention',
            self::SourceDeleted => 'source_deleted',
            self::Requested => 'requested',
            self::Released => 'released',
        };
    }
}
