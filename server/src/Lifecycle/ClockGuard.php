<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Clock;
use Bakkit\Server\ServerState;

/**
 * Every deadline here is measured with the host's clock. A clock that is
 * set a month ahead by mistake would make everything pending look due, so
 * a step forward larger than cron's rhythm can explain stops all removal
 * until the administrator has looked (ADR 0010, section 9). A host that
 * was down for longer than the limit stops the same way: the cost of a
 * needless stop is a later deletion.
 */
final class ClockGuard
{
    public const MAX_STEP_SECONDS = 86400;

    private const LAST_SEEN = 'lifecycle_clock';
    private const SUSPENDED = 'lifecycle_suspended';

    public function __construct(private readonly ServerState $state, private readonly Clock $clock)
    {
    }

    /**
     * Cron calls this once per run, before any lifecycle work.
     *
     * @return bool whether removal may go on
     */
    public function observe(): bool
    {
        if ($this->suspended() !== null) {
            return false;
        }
        $now = $this->clock->now()->getTimestamp();
        $last = $this->state->get(self::LAST_SEEN);
        if ($last !== null && $now - (int) $last > self::MAX_STEP_SECONDS) {
            $this->state->set(self::SUSPENDED, sprintf(
                'the clock went from %s to %s between two runs',
                gmdate('Y-m-d\TH:i:s\Z', (int) $last),
                gmdate('Y-m-d\TH:i:s\Z', $now),
            ));
            return false;
        }
        // A clock that went back does not move the mark, and DeadlineClock
        // keeps deadlines from being written earlier than it.
        if ($last === null || $now > (int) $last) {
            $this->state->set(self::LAST_SEEN, (string) $now);
        }
        return true;
    }

    /** The latest time a cron run has seen, Unix seconds; null before the first run. */
    public function lastSeen(): ?int
    {
        $last = $this->state->get(self::LAST_SEEN);
        return $last === null ? null : (int) $last;
    }

    /** Why removal is stopped, null when it is not. */
    public function suspended(): ?string
    {
        $reason = $this->state->get(self::SUSPENDED);
        return $reason === null || $reason === '' ? null : $reason;
    }

    /** The administrator confirms that the clock is right as it is now. */
    public function accept(): void
    {
        $this->state->set(self::LAST_SEEN, (string) $this->clock->now()->getTimestamp());
        $this->state->set(self::SUSPENDED, '');
    }
}
