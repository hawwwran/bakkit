<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Http;

final class Response
{
    /**
     * @param array<string, mixed> $body encoded as JSON
     * @param array<string, string> $headers
     */
    public function __construct(
        public readonly int $status,
        public readonly array $body,
        public readonly array $headers = [],
    ) {
    }

    /**
     * API error envelope. `code` is the stable machine-readable part; nothing
     * about the server's internals belongs in an error body.
     *
     * @param array<string, string> $headers
     */
    public static function error(int $status, string $code, array $headers = []): self
    {
        return new self($status, ['error' => ['code' => $code]], $headers);
    }

    public function send(): void
    {
        http_response_code($this->status);
        header('Content-Type: application/json; charset=utf-8');
        // Lifecycle state and capabilities must never be served stale.
        header('Cache-Control: no-store');
        header('X-Content-Type-Options: nosniff');
        foreach ($this->headers as $name => $value) {
            header($name . ': ' . $value);
        }
        echo json_encode($this->body, JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR), "\n";
    }
}
