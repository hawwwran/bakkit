<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Diagnostics;

/** Result of one diagnostic check. `detail` is for the administrator only. */
final class Check
{
    public function __construct(
        public readonly string $name,
        public readonly bool $passed,
        public readonly string $detail,
    ) {
    }
}
