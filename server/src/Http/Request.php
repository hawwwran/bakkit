<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Http;

final class Request
{
    /** @param string $path path below the deployment directory, e.g. "/api/v1/health" */
    public function __construct(
        public readonly string $method,
        public readonly string $path,
    ) {
    }

    /**
     * Builds the request from the SAPI. The server may live in a subdirectory
     * (https://example.org/apps/bakkit/), so the directory of the front
     * controller is stripped from the request path.
     *
     * @param array<string, mixed> $server $_SERVER
     */
    public static function fromGlobals(array $server): self
    {
        $path = parse_url((string) ($server['REQUEST_URI'] ?? '/'), PHP_URL_PATH);
        $path = is_string($path) ? rawurldecode($path) : '/';
        $base = rtrim(str_replace('\\', '/', dirname((string) ($server['SCRIPT_NAME'] ?? '/index.php'))), '/');
        if ($base !== '' && str_starts_with($path, $base . '/')) {
            $path = substr($path, strlen($base));
        }
        return new self(strtoupper((string) ($server['REQUEST_METHOD'] ?? 'GET')), $path);
    }
}
