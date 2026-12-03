<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Ed25519SelfTest;
use PHPUnit\Framework\TestCase;

final class Ed25519SelfTestTest extends TestCase
{
    public function testRealSodiumVerificationPassesTheSelfTest(): void
    {
        self::assertNull(Ed25519SelfTest::failure());
    }

    /** The embedded vectors must be the published ones, not a private copy that drifted. */
    public function testEmbeddedVectorsMatchTheSharedFixture(): void
    {
        $fixture = json_decode(
            (string) file_get_contents(self::fixturePath()),
            true,
            flags: JSON_THROW_ON_ERROR,
        );
        $published = array_map(
            static fn (array $vector): array => [$vector['public_key'], $vector['message'], $vector['signature']],
            $fixture['vectors'],
        );
        self::assertSame($published, Ed25519SelfTest::vectors());
        self::assertCount(3, $published);
    }

    /** A04 groundwork: signatures are bound to the exact message and key. */
    public function testASignatureDoesNotVerifyUnderAnotherVectorsKeyOrMessage(): void
    {
        [[$keyOne, $messageOne, $signatureOne], [$keyTwo, $messageTwo]] = Ed25519SelfTest::vectors();
        self::assertTrue(
            sodium_crypto_sign_verify_detached(hex2bin($signatureOne), hex2bin($messageOne), hex2bin($keyOne)),
        );
        self::assertFalse(
            sodium_crypto_sign_verify_detached(hex2bin($signatureOne), hex2bin($messageOne), hex2bin($keyTwo)),
        );
        self::assertFalse(
            sodium_crypto_sign_verify_detached(hex2bin($signatureOne), hex2bin($messageTwo), hex2bin($keyOne)),
        );
    }

    private static function fixturePath(): string
    {
        return dirname(__DIR__, 3) . '/fixtures/crypto/ed25519-rfc8032.json';
    }
}
