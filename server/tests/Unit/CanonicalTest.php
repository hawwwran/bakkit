<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Auth\Canonical;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class CanonicalTest extends TestCase
{
    public function testFieldsAreWrittenInOrderAfterTheDomainTag(): void
    {
        $encoded = (new Canonical('bakkit/v1/test'))
            ->u8(0xab)
            ->u32(0x01020304)
            ->u64(0x0102030405060708)
            ->i64(-2)
            ->fixed('abcd', 4)
            ->bytes('xyz')
            ->bytes('')
            ->finish();
        self::assertSame(
            bin2hex("bakkit/v1/test\0") . 'ab' . '01020304' . '0102030405060708' . 'fffffffffffffffe'
                . bin2hex('abcd') . '00000003' . bin2hex('xyz') . '00000000',
            bin2hex($encoded),
        );
    }

    /** A value that does not fit its field is a bug in the caller, never a silently different message. */
    #[DataProvider('outOfRange')]
    public function testValuesOutsideTheirFieldAreRefused(callable $write): void
    {
        $this->expectException(\InvalidArgumentException::class);
        $write(new Canonical('bakkit/v1/test'));
    }

    /** @return array<string, array{callable(Canonical): mixed}> */
    public static function outOfRange(): array
    {
        return [
            'u8 negative' => [static fn (Canonical $c) => $c->u8(-1)],
            'u8 too large' => [static fn (Canonical $c) => $c->u8(256)],
            'u32 negative' => [static fn (Canonical $c) => $c->u32(-1)],
            'u32 too large' => [static fn (Canonical $c) => $c->u32(0x100000000)],
            'u64 negative' => [static fn (Canonical $c) => $c->u64(-1)],
            'fixed too short' => [static fn (Canonical $c) => $c->fixed('abc', 4)],
            'fixed too long' => [static fn (Canonical $c) => $c->fixed('abcde', 4)],
        ];
    }
}
