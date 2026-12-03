<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

/**
 * Server time in UTC. Lifecycle code takes a Clock instead of calling time()
 * so deadline tests can inject one; client-supplied times never go through it.
 */
interface Clock
{
    public function now(): \DateTimeImmutable;
}
