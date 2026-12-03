<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Auth;

/**
 * Canonical encoding of signed messages (ADR 0007, section 1): a domain tag,
 * a zero byte, then fields in a fixed order. Integers are big-endian, byte
 * strings of variable length carry a u32 length. There is one encoding of a
 * value, so a signature cannot be moved between two readings of it.
 */
final class Canonical
{
    private string $bytes;

    public function __construct(string $domain)
    {
        $this->bytes = $domain . "\0";
    }

    public function u8(int $value): self
    {
        if ($value < 0 || $value > 0xff) {
            throw new \InvalidArgumentException('u8 out of range');
        }
        $this->bytes .= chr($value);
        return $this;
    }

    public function u32(int $value): self
    {
        if ($value < 0 || $value > 0xffffffff) {
            throw new \InvalidArgumentException('u32 out of range');
        }
        $this->bytes .= pack('N', $value);
        return $this;
    }

    /** PHP integers are signed, so the upper half of u64 is not representable. */
    public function u64(int $value): self
    {
        if ($value < 0) {
            throw new \InvalidArgumentException('u64 out of range');
        }
        $this->bytes .= pack('J', $value);
        return $this;
    }

    public function i64(int $value): self
    {
        $this->bytes .= pack('J', $value);
        return $this;
    }

    public function fixed(string $bytes, int $length): self
    {
        if (strlen($bytes) !== $length) {
            throw new \InvalidArgumentException("expected $length bytes");
        }
        $this->bytes .= $bytes;
        return $this;
    }

    public function bytes(string $bytes): self
    {
        $this->u32(strlen($bytes));
        $this->bytes .= $bytes;
        return $this;
    }

    public function finish(): string
    {
        return $this->bytes;
    }
}
