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

    /**
     * @param int $maxBytes what this route accepts; most take a small document
     * @param int $depth how deeply the document may nest
     * @throws ApiError
     */
    public static function fromRequest(Request $request, int $maxBytes = Request::MAX_BODY_BYTES, int $depth = 4): self
    {
        if ($request->body === null || strlen($request->body) > $maxBytes) {
            throw new ApiError(413, 'REQUEST_TOO_LARGE');
        }
        try {
            $values = json_decode($request->body, true, $depth, JSON_THROW_ON_ERROR | JSON_BIGINT_AS_STRING);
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

    /**
     * A list of objects with at most `$max` entries.
     *
     * @return list<self>
     * @throws ApiError
     */
    public function objects(string $name, int $max): array
    {
        $value = $this->values[$name] ?? null;
        if (!is_array($value) || !array_is_list($value) || count($value) > $max) {
            throw ApiError::invalidRequest();
        }
        return array_map(static function (mixed $entry): self {
            if (!is_array($entry) || array_is_list($entry)) {
                throw ApiError::invalidRequest();
            }
            return new self($entry);
        }, $value);
    }

    /** @throws ApiError */
    public function raw(string $name): mixed
    {
        return $this->values[$name] ?? throw ApiError::invalidRequest();
    }

    /**
     * A 16-byte ID from a route's path. One that is not such an ID names
     * nothing, so the answer is the one for a path that does not exist.
     *
     * @param array<string, string> $path
     * @throws ApiError
     */
    public static function pathId(array $path, string $name): string
    {
        return self::decodeHex($path[$name] ?? null, 16) ?? throw new ApiError(404, 'NOT_FOUND');
    }

    /**
     * A whole number from the query string, `$default` when it is not given.
     *
     * @throws ApiError
     */
    public static function queryInt(Request $request, string $name, int $min, int $max, int $default): int
    {
        $value = $request->query[$name] ?? null;
        if ($value === null) {
            return $default;
        }
        if (!ctype_digit($value) || strlen($value) > 18 || (int) $value < $min || (int) $value > $max) {
            throw ApiError::invalidRequest();
        }
        return (int) $value;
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
