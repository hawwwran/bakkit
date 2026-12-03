<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

/**
 * The periodic job a shared host runs through its cron panel. Each run does a
 * bounded amount of work and exits: there is no daemon and no long-lived
 * worker. For now a run only records that it happened; reservation cleanup,
 * retention and collection batches join it in later milestones.
 */
final class Cron
{
    /** Cron is expected every few minutes; older than this is reported as stopped. */
    public const MAX_HEARTBEAT_AGE_SECONDS = 900;

    public function __construct(
        private readonly ServerState $state,
        private readonly Clock $clock,
        private readonly string $serverId,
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
