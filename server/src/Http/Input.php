<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Http;

use Bakkit\Server\ApiError;

/**
 * Typed access to a JSON request body. Every getter refuses a missing or
 * malformed value with the same INVALID_REQUEST error; binary values are
 * lowercase hex of an exact length.
 */
final class Input
{
    /** @param array<array-key, mixed> $values */
    private function __construct(private readonly array $values)
    {
    }

    /** @throws ApiError */
    public static function fromRequest(Request $request): self
    {
        if ($request->body === null) {
            throw new ApiError(413, 'REQUEST_TOO_LARGE');
        }
        try {
            $values = json_decode($request->body, true, 4, JSON_THROW_ON_ERROR | JSON_BIGINT_AS_STRING);
        } catch (\JsonException) {
            throw ApiError::invalidRequest();
        }
        if (!is_array($values) || array_is_list($values)) {
            throw ApiError::invalidRequest();
        }
        return new self($values);
    }

    /** @throws ApiError */
    public function hex(string $name, int $bytes): string
    {
        $decoded = self::decodeHex($this->values[$name] ?? null, $bytes);
        if ($decoded === null) {
            throw ApiError::invalidRequest();
        }
        return $decoded;
    }

    /** @throws ApiError */
    public function int(string $name, int $min = 0, int $max = PHP_INT_MAX): int
    {
        $value = $this->values[$name] ?? null;
        if (!is_int($value) || $value < $min || $value > $max) {
            throw ApiError::invalidRequest();
        }
        return $value;
    }

    /** @throws ApiError */
    public function string(string $name): string
    {
        $value = $this->values[$name] ?? null;
        if (!is_string($value)) {
            throw ApiError::invalidRequest();
        }
        return $value;
    }

    /** @throws ApiError */
    public function object(string $name): self
    {
        $value = $this->values[$name] ?? null;
        if (!is_array($value) || array_is_list($value)) {
            throw ApiError::invalidRequest();
        }
        return new self($value);
    }

    /** Raw bytes for exactly `$bytes` bytes of lowercase hex, null for anything else. */
    public static function decodeHex(mixed $value, int $bytes): ?string
    {
        if (!is_string($value) || strlen($value) !== 2 * $bytes || preg_match('/\A[0-9a-f]*\z/', $value) !== 1) {
            return null;
        }
        $decoded = hex2bin($value);
        return $decoded === false ? null : $decoded;
    }
}
