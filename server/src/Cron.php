<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

/**
 * The periodic job a shared host runs through its cron panel. Each run does a
 * bounded amount of work and exits: there is no daemon and no long-lived
 * worker. A run does what CronJob hands it: it applies the accounts of the
 * configuration, removes what has expired on its own (challenges, session
 * tokens, rate-limit windows), runs the bounded batches (the reconciler,
 * lease expiry and, behind the clock guard, retention and the collector)
 * and records that it happened.
 */
final class Cron
{
    /**
     * Cron is expected every 15 minutes or more often, a common minimum of
     * hosting panels; older than this, with room for missed runs, is
     * reported as stopped.
     */
    public const MAX_HEARTBEAT_AGE_SECONDS = 3600;

    /** @param list<\Closure(): int> $cleanups each does a bounded amount of work */
    public function __construct(
        private readonly ServerState $state,
        private readonly Clock $clock,
        private readonly string $serverId,
        private readonly array $cleanups = [],
    ) {
    }

    /**
     * @throws \RuntimeException when the database was initialized for another
     *         server: cron work is destructive and must not run on it
     */
    public function run(): void
    {
        if ($this->state->get(ServerState::SERVER_ID) !== $this->serverId) {
            throw new \RuntimeException('the database is not initialized for the configured server_id');
        }
        foreach ($this->cleanups as $cleanup) {
            $cleanup();
        }
        $this->state->set(ServerState::CRON_HEARTBEAT, $this->clock->now()->format(\DATE_ATOM));
    }

    public function heartbeatAgeSeconds(): ?int
    {
        $heartbeat = $this->state->get(ServerState::CRON_HEARTBEAT);
        if ($heartbeat === null) {
            return null;
        }
        return $this->clock->now()->getTimestamp() - (new \DateTimeImmutable($heartbeat))->getTimestamp();
    }
}
