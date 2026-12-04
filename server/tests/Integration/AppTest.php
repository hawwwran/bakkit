<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\App;
use Bakkit\Server\Http\Request;
use Bakkit\Server\ServerState;
use Bakkit\Server\Tests\TestEnvironment;

final class AppTest extends DatabaseTestCase
{
    private function app(): App
    {
        return new App($this->config, $this->clock, self::serverDir());
    }

    /**
     * The client's parser is tested against the same fixture, so the two
     * sides cannot drift apart unnoticed.
     */
    public function testCapabilitiesMatchTheSharedContractFixture(): void
    {
        $fixture = json_decode(
            (string) file_get_contents(dirname(__DIR__, 3) . '/fixtures/protocol/capabilities-v1.json'),
            true,
            flags: JSON_THROW_ON_ERROR,
        );
        $response = $this->app()->handle(new Request('GET', '/api/v1/capabilities'));

        self::assertSame(200, $response->status);
        self::assertSame(array_replace($fixture, ['server_id' => TestEnvironment::SERVER_ID]), $response->body);
    }

    public function testCapabilitiesReportTheConfiguredDeletionProtection(): void
    {
        $config = TestEnvironment::config($this->storageDir, ['deletion_protection_days' => 14]);
        $response = (new App($config, $this->clock, self::serverDir()))
            ->handle(new Request('GET', '/api/v1/capabilities'));
        self::assertSame(14, $response->body['policy']['deletion_protection_days']);
    }

    public function testHealthIsOkOnlyOnceTheServerIsInitialized(): void
    {
        $health = new Request('GET', '/api/v1/health');

        $before = $this->app()->handle($health);
        self::assertSame(503, $before->status);
        self::assertSame(['status' => 'unavailable'], $before->body, 'no detail leaves the server');

        $this->migrator()->migrate();
        (new ServerState($this->pdo, $this->clock))->setOnce(ServerState::SERVER_ID, TestEnvironment::SERVER_ID);

        $after = $this->app()->handle($health);
        self::assertSame(200, $after->status);
        self::assertSame(['status' => 'ok'], $after->body);
    }

    /**
     * Mid-upgrade the old code meets a newer schema, or the new code an
     * older one: neither serves anything from the database.
     */
    public function testNoRouteOfTheDatabaseIsServedWithAnotherSchema(): void
    {
        $this->migrator()->migrate();
        (new ServerState($this->pdo, $this->clock))->setOnce(ServerState::SERVER_ID, TestEnvironment::SERVER_ID);
        $lookup = new Request('GET', '/api/v1/accounts', ['alias' => ''], '', null, '198.51.100.7');
        // Served from the database: there is no such account yet.
        self::assertSame(['error' => ['code' => 'ACCOUNT_NOT_FOUND']], $this->app()->handle($lookup)->body);

        $latest = $this->migrator()->latestVersion();
        $this->pdo->prepare('INSERT INTO schema_migrations (version, name, applied_at) VALUES (?, ?, ?)')
            ->execute([$latest + 1, 'from_a_newer_release', '2026-01-01 12:00:00.000000']);
        $newer = $this->app()->handle($lookup);
        self::assertSame(503, $newer->status);
        self::assertSame(['error' => ['code' => 'SERVER_UPGRADING']], $newer->body);
        self::assertSame('60', $newer->headers['Retry-After']);

        $this->pdo->exec('DELETE FROM schema_migrations WHERE version >= ' . $latest);
        self::assertSame(503, $this->app()->handle($lookup)->status, 'an older schema');
        self::assertSame(200, $this->app()->handle(new Request('GET', '/api/v1/capabilities'))->status, 'nothing of the database');
    }

    public function testUnknownPathIsNotFound(): void
    {
        foreach (['/', '/api/v1', '/api/v1/capabilities/', '/api/v2/capabilities', '/api/v1/purge'] as $path) {
            $response = $this->app()->handle(new Request('GET', $path));
            self::assertSame(404, $response->status, $path);
            self::assertSame(['error' => ['code' => 'NOT_FOUND']], $response->body, $path);
        }
    }

    public function testOtherMethodsAreRefused(): void
    {
        foreach (['POST', 'PUT', 'DELETE', 'PATCH'] as $method) {
            $response = $this->app()->handle(new Request($method, '/api/v1/capabilities'));
            self::assertSame(405, $response->status, $method);
            self::assertSame(['error' => ['code' => 'METHOD_NOT_ALLOWED']], $response->body, $method);
            self::assertSame('GET', $response->headers['Allow'], $method);
        }
    }
}
