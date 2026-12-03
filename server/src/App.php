<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use Bakkit\Server\Diagnostics\Diagnostics;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Response;

/** Routes one request. Holds no state between requests. */
final class App
{
    public const API_VERSION = 1;
    public const REPOSITORY_FORMAT = 1;

    public function __construct(
        private readonly Config $config,
        private readonly Clock $clock,
        private readonly string $serverDir,
    ) {
    }

    public function handle(Request $request): Response
    {
        $routes = [
            '/api/v1/capabilities' => $this->capabilities(...),
            '/api/v1/health' => $this->health(...),
        ];
        $handler = $routes[$request->path] ?? null;
        if ($handler === null) {
            return Response::error(404, 'NOT_FOUND');
        }
        if ($request->method !== 'GET') {
            return Response::error(405, 'METHOD_NOT_ALLOWED', ['Allow' => 'GET']);
        }
        return $handler();
    }

    private function capabilities(): Response
    {
        return new Response(200, [
            'product' => 'bakkit',
            'server_id' => $this->config->serverId,
            'api_versions' => [self::API_VERSION],
            'repository_formats' => [self::REPOSITORY_FORMAT],
            'signature_algorithms' => ['ed25519'],
            'policy' => [
                'deletion_protection_days' => $this->config->deletionProtectionDays,
            ],
        ]);
    }

    /** Public and unauthenticated, so it answers yes or no and nothing else. */
    private function health(): Response
    {
        $diagnostics = new Diagnostics($this->config, $this->clock, $this->serverDir);
        foreach ($diagnostics->serving() as $check) {
            if (!$check->passed) {
                return new Response(503, ['status' => 'unavailable']);
            }
        }
        return new Response(200, ['status' => 'ok']);
    }
}
