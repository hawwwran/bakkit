<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Support;

/** Thrown from a step hook: the process stops here, and the database rolls its open transaction back. */
final class SimulatedCrash extends \RuntimeException
{
    /** @return \Closure(string): void a step hook that stops at the named step */
    public static function at(string $step): \Closure
    {
        return static function (string $reached) use ($step): void {
            if ($reached === $step) {
                throw new self($step);
            }
        };
    }
}
