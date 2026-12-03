<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Http;

final class Request
{
    /** What a route with a JSON body accepts unless it says otherwise (ADR 0008, section 9). */
    public const MAX_BODY_BYTES = 64 * 1024;
    /** The largest JSON body of any route: an upload plan or a commit (ADR 0009, section 3). */
    public const MAX_JSON_BYTES = 1024 * 1024;

    /**
     * @param string $path path below the deployment directory, e.g. "/api/v1/health"
     * @param array<string, string> $query
     * @param ?string $body null when the body was larger than MAX_JSON_BYTES
     * @param ?int $contentLength the declared length of the body, when there is one
     */
    public function __construct(
        public readonly string $method,
        public readonly string $path,
        public readonly array $query = [],
        public readonly ?string $body = '',
        public readonly ?string $authorization = null,
        public readonly string $remoteAddress = '',
        public readonly ?int $contentLength = null,
        private readonly bool $bodyFromSapi = false,
    ) {
    }

    /**
     * The body as a stream, for the one route that takes an object's
     * ciphertext and must not hold it in memory.
     *
     * @return resource
     */
    public function openBody()
    {
        if ($this->bodyFromSapi) {
            // Can be opened again although `fromGlobals` read its beginning.
            return fopen('php://input', 'rb');
        }
        $stream = fopen('php://memory', 'w+b');
        fwrite($stream, (string) $this->body);
        rewind($stream);
        return $stream;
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

        parse_str((string) ($server['QUERY_STRING'] ?? ''), $parsed);
        $query = array_filter($parsed, is_string(...));

        // Apache with CGI or FastCGI hands the header over under the second
        // name after an internal redirect, and not at all without a rewrite rule.
        $authorization = $server['HTTP_AUTHORIZATION'] ?? $server['REDIRECT_HTTP_AUTHORIZATION'] ?? null;

        return new self(
            strtoupper((string) ($server['REQUEST_METHOD'] ?? 'GET')),
            $path,
            $query,
            self::readBody($server),
            is_string($authorization) ? $authorization : null,
            (string) ($server['REMOTE_ADDR'] ?? ''),
            isset($server['CONTENT_LENGTH']) && ctype_digit((string) $server['CONTENT_LENGTH'])
                ? (int) $server['CONTENT_LENGTH']
                : null,
            bodyFromSapi: true,
        );
    }

    /** The bearer token as raw bytes, or null when the header is absent or malformed. */
    public function bearerToken(): ?string
    {
        if ($this->authorization === null || preg_match('/\ABearer ([0-9a-f]{2,256})\z/', $this->authorization, $match) !== 1) {
            return null;
        }
        $token = strlen($match[1]) % 2 === 0 ? hex2bin($match[1]) : false;
        return $token === false ? null : $token;
    }

    /** @param array<string, mixed> $server */
    private static function readBody(array $server): ?string
    {
        if ((int) ($server['CONTENT_LENGTH'] ?? 0) > self::MAX_JSON_BYTES) {
            return null;
        }
        // One byte more than allowed is read to notice a body without a declared length.
        $body = file_get_contents('php://input', length: self::MAX_JSON_BYTES + 1);
        return $body === false || strlen($body) > self::MAX_JSON_BYTES ? null : $body;
    }
}
