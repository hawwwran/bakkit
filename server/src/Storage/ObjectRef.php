<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

/**
 * Type and ID of one object, validated: everything that builds a storage
 * path or an SQL key from client input goes through here first.
 */
final readonly class ObjectRef
{
    public const CHUNK = 1;
    public const MANIFEST = 2;
    public const CHUNK_LIST = 3;

    private function __construct(public int $type, public string $id)
    {
    }

    /** Bytes of an ID of this type, null for an unknown type. */
    public static function idLength(int $type): ?int
    {
        return match ($type) {
            self::CHUNK => 32,
            self::MANIFEST, self::CHUNK_LIST => 16,
            default => null,
        };
    }

    public static function of(int $type, string $id): ?self
    {
        return self::idLength($type) === strlen($id) ? new self($type, $id) : null;
    }

    public static function fromHex(int $type, mixed $hex): ?self
    {
        $length = self::idLength($type);
        if ($length === null || !is_string($hex) || strlen($hex) !== 2 * $length || preg_match('/\A[0-9a-f]*\z/', $hex) !== 1) {
            return null;
        }
        return new self($type, (string) hex2bin($hex));
    }

    public static function manifest(string $id): self
    {
        return self::of(self::MANIFEST, $id) ?? throw new \InvalidArgumentException('a manifest ID has 16 bytes');
    }

    /** What an object of this type may refer to: a chunk nothing, a chunk list chunks, a manifest either. */
    public function mayReferTo(self $child): bool
    {
        return match ($this->type) {
            self::CHUNK => false,
            self::CHUNK_LIST => $child->type === self::CHUNK,
            default => $child->type === self::CHUNK || $child->type === self::CHUNK_LIST,
        };
    }

    public function hex(): string
    {
        return bin2hex($this->id);
    }

    /** One type byte and the ID: the form references are stored and compared in. */
    public function packed(): string
    {
        return chr($this->type) . $this->id;
    }

    /**
     * @return list<self>
     * @throws \UnexpectedValueException when the bytes are not a sequence of packed references
     */
    public static function unpackList(string $packed): array
    {
        $refs = [];
        for ($offset = 0, $end = strlen($packed); $offset < $end;) {
            $type = ord($packed[$offset]);
            $length = self::idLength($type);
            if ($length === null || $offset + 1 + $length > $end) {
                throw new \UnexpectedValueException('malformed reference list');
            }
            $refs[] = new self($type, substr($packed, $offset + 1, $length));
            $offset += 1 + $length;
        }
        return $refs;
    }
}
