<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Http;

final class Response
{
    /**
     * @param array<string, mixed> $body encoded as JSON
     * @param array<string, string> $headers
     * @param ?string $file sent as the body when set; `$body` is ignored then
     */
    public function __construct(
        public readonly int $status,
        public readonly array $body,
        public readonly array $headers = [],
        public readonly ?string $file = null,
        public readonly int $fileSize = 0,
    ) {
    }

    /**
     * API error envelope. `code` is the stable machine-readable part; nothing
     * about the server's internals belongs in an error body.
     *
     * @param array<string, string> $headers
     * @param array<string, int> $details
     */
    public static function error(int $status, string $code, array $headers = [], array $details = []): self
    {
        return new self($status, ['error' => ['code' => $code] + $details], $headers);
    }

    /** The bytes of a stored object instead of a JSON body. */
    public static function file(string $path, int $size): self
    {
        return new self(200, [], [], $path, $size);
    }

    public function send(): void
    {
        http_response_code($this->status);
        if ($this->file !== null) {
            $this->sendFile($this->file);
            return;
        }
        header('Content-Type: application/json; charset=utf-8');
        // Lifecycle state and capabilities must never be served stale.
        header('Cache-Control: no-store');
        header('X-Content-Type-Options: nosniff');
        foreach ($this->headers as $name => $value) {
            header($name . ': ' . $value);
        }
        echo json_encode($this->body, JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR), "\n";
    }

    private function sendFile(string $path): void
    {
        $handle = @fopen($path, 'rb');
        if ($handle === false) {
            // The row said the file was there. Nothing was sent yet, so the
            // client gets an error it can tell from a short body.
            self::error(500, 'INTERNAL_ERROR')->send();
            return;
        }
        // Ciphertext: opaque bytes that no browser should try to interpret.
        header('Content-Type: application/octet-stream');
        header('Content-Length: ' . $this->fileSize);
        header('Cache-Control: no-store');
        header('X-Content-Type-Options: nosniff');
        fpassthru($handle);
        fclose($handle);
    }
}
