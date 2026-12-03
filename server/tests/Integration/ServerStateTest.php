<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Cron;
use Bakkit\Server\ServerState;
use Bakkit\Server\Tests\TestEnvironment;

final class ServerStateTest extends DatabaseTestCase
{
    private ServerState $state;

    protected function setUp(): void
    {
        parent::setUp();
        $this->migrator()->migrate();
        $this->state = new ServerState($this->pdo, $this->clock);
    }

    public function testUnknownNameIsNull(): void
    {
        self::assertNull($this->state->get('missing'));
    }

    public function testSetReplacesTheValue(): void
    {
        $this->state->set('name', 'first');
        $this->state->set('name', 'second');
        self::assertSame('second', $this->state->get('name'));
    }

    public function testSetOnceKeepsTheFirstValue(): void
    {
        self::assertSame('first', $this->state->setOnce(ServerState::SERVER_ID, 'first'));
        self::assertSame('first', $this->state->setOnce(ServerState::SERVER_ID, 'second'));
        self::assertSame('first', $this->state->get(ServerState::SERVER_ID));
    }

    public function testCronHeartbeatAgeFollowsServerTime(): void
    {
        $this->state->setOnce(ServerState::SERVER_ID, TestEnvironment::SERVER_ID);
        $cron = new Cron($this->state, $this->clock, TestEnvironment::SERVER_ID);
        self::assertNull($cron->heartbeatAgeSeconds(), 'cron has never run');

        $cron->run();
        self::assertSame(0, $cron->heartbeatAgeSeconds());

        $this->clock->advanceSeconds(125);
        self::assertSame(125, $cron->heartbeatAgeSeconds());

        $cron->run();
        self::assertSame(0, $cron->heartbeatAgeSeconds());
    }

    /** Cron work will delete data; it must not run on another server's database. */
    public function testCronRefusesADatabaseOfAnotherServer(): void
    {
        $foreign = new Cron($this->state, $this->clock, 'srv_ffffffffffffffffffffffffffffffff');
        foreach ([null, TestEnvironment::SERVER_ID] as $storedId) {
            if ($storedId !== null) {
                $this->state->setOnce(ServerState::SERVER_ID, $storedId);
            }
            try {
                $foreign->run();
                self::fail('cron ran on a database that is not this server\'s');
            } catch (\RuntimeException $error) {
                self::assertStringContainsString('not initialized for the configured server_id', $error->getMessage());
            }
            self::assertNull($this->state->get(ServerState::CRON_HEARTBEAT));
        }
    }
}
