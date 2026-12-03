<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Auth;

/** Management operations, each authorized by its own signature (ADR 0008, section 6; ADR 0010, section 8). */
enum Operation: int
{
    case EnrollDevice = 1;
    case RevokeDevice = 2;
    case ScheduleClosure = 3;
    case CancelClosure = 4;
    case ScheduleRemoval = 5;
    case RecallVersion = 6;
    case ReleaseHold = 7;
}
