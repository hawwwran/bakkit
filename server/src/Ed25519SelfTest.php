<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

/**
 * Known-answer test of the Ed25519 verification this server relies on.
 *
 * `function_exists('sodium_crypto_sign_verify_detached')` only shows that a
 * function is there. This runs it: the RFC 8032 section 7.1 vectors must
 * verify, and each must stop verifying when its message, signature or public
 * key is altered. The vectors are public test data, not secrets.
 */
final class Ed25519SelfTest
{
    /** [public key, message, signature], hex. Also in fixtures/crypto/ed25519-rfc8032.json. */
    private const VECTORS = [
        [
            'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a',
            '',
            'e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155'
            . '5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b',
        ],
        [
            '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
            '72',
            '92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da'
            . '085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00',
        ],
        [
            'fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025',
            'af82',
            '6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac'
            . '18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a',
        ],
    ];

    /** @return list<array{string, string, string}> */
    public static function vectors(): array
    {
        return self::VECTORS;
    }

    /** Null when verification behaves correctly, otherwise what went wrong. */
    public static function failure(): ?string
    {
        if (!function_exists('sodium_crypto_sign_verify_detached')) {
            return 'the sodium extension is not available';
        }
        foreach (self::VECTORS as $index => [$publicKeyHex, $messageHex, $signatureHex]) {
            $number = $index + 1;
            $publicKey = hex2bin($publicKeyHex);
            $message = hex2bin($messageHex);
            $signature = hex2bin($signatureHex);
            if (!self::verifies($signature, $message, $publicKey)) {
                return "RFC 8032 vector $number was rejected";
            }
            if (self::verifies($signature, $message . "\x00", $publicKey)) {
                return "vector $number verified with an altered message";
            }
            if (self::verifies(self::flipFirstBit($signature), $message, $publicKey)) {
                return "vector $number verified with an altered signature";
            }
            if (self::verifies($signature, $message, self::flipFirstBit($publicKey))) {
                return "vector $number verified with an altered public key";
            }
        }
        return null;
    }

    private static function verifies(string $signature, string $message, string $publicKey): bool
    {
        try {
            return sodium_crypto_sign_verify_detached($signature, $message, $publicKey);
        } catch (\SodiumException) {
            return false;
        }
    }

    private static function flipFirstBit(string $bytes): string
    {
        $bytes[0] = chr(ord($bytes[0]) ^ 1);
        return $bytes;
    }
}
