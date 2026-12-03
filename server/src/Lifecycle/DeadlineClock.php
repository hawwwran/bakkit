<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Clock;

/**
 * The clock deadlines are written and checked with: the host's, and never
 * earlier than the latest time a cron run has seen (ADR 0010, section 9).
 *
 * A host whose clock is behind for a while (started without its time, set
 * wrong by hand) would otherwise write `requested_at` and `eligible_at` in
 * the past, and once the clock is right again those deadlines would be over
 * before the delay they stand for.
 */
final class DeadlineClock implements Clock
{
    private ?int $lastSeen = null;

    public function __construct(private readonly Clock $clock, private readonly ClockGuard $guard)
    {
    }

    public function now(): \DateTimeImmutable
    {
        // Read once: this object lives for one request or one cron run, and
        // an older mark only makes the floor lower.
        $this->lastSeen ??= $this->guard->lastSeen() ?? 0;
        $now = $this->clock->now();
        return $this->lastSeen > $now->getTimestamp() ? $now->setTimestamp($this->lastSeen) : $now;
    }
}
