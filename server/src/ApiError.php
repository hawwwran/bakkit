<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

/**
 * A request the server refuses, with the HTTP status and the stable code the
 * client sees. Nothing else about the refusal leaves the server.
 */
final class ApiError extends \RuntimeException
{
    /**
     * @param array<string, string> $headers
     * @param array<string, int> $details numbers the client needs to act on the refusal
     */
    public function __construct(
        public readonly int $status,
        public readonly string $errorCode,
        public readonly array $headers = [],
        public readonly array $details = [],
    ) {
        parent::__construct($errorCode);
    }

    public static function invalidRequest(): self
    {
        return new self(400, 'INVALID_REQUEST');
    }

    /**
     * One answer for an unknown, used or expired challenge, a key that may
     * not do this and a signature that does not verify: the caller learns
     * that it failed, not which check did.
     */
    public static function authenticationFailed(): self
    {
        return new self(401, 'AUTHENTICATION_FAILED');
    }
}
