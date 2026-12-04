<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Diagnostics\Check;
use Bakkit\Server\Diagnostics\WebChecks;
use PHPUnit\Framework\TestCase;

final class WebChecksTest extends TestCase
{
    private const URL = 'https://example.org/bakkit/';
    private const POLICY = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

    /**
     * A host that serves Bakkit as .htaccess asks, with `$change` applied.
     *
     * @param array<string, array{status: int, headers: array<string, string>, body: string}|string> $change
     * @return array<string, bool>
     */
    private static function outcomes(array $change = []): array
    {
        $answers = $change + [
            self::URL . 'api/v1/health' => ['status' => 200, 'headers' => [], 'body' => '{"status":"ok"}'],
            self::URL => ['status' => 200, 'headers' => [
                'content-security-policy' => self::POLICY,
                'x-content-type-options' => 'nosniff',
                'referrer-policy' => 'no-referrer',
            ], 'body' => '<!doctype html>'],
            self::URL . 'wasm/bakkit_wasm_bg.wasm' => ['status' => 200, 'headers' => ['content-type' => 'application/wasm'], 'body' => "\0asm"],
            self::URL . 'cron.php' => ['status' => 200, 'headers' => [], 'body' => "skipped\n"],
        ];
        $fetch = static fn (string $url): array|string => $answers[$url] ?? ['status' => 404, 'headers' => [], 'body' => ''];
        $outcomes = [];
        foreach ((new WebChecks(self::URL, $fetch))->all() as $check) {
            self::assertInstanceOf(Check::class, $check);
            $outcomes[$check->name] = $check->passed;
        }
        return $outcomes;
    }

    public function testAHostThatFollowsTheRulesPasses(): void
    {
        self::assertSame(['web-health' => true, 'web-page' => true, 'web-wasm' => true, 'web-cron' => true, 'web-private' => true], self::outcomes());
    }

    public function testAMissingRewriteFailsTheApi(): void
    {
        self::assertFalse(self::outcomes([self::URL . 'api/v1/health' => ['status' => 404, 'headers' => [], 'body' => '']])['web-health']);
    }

    public function testAPageWithoutItsPolicyFails(): void
    {
        $bare = ['status' => 200, 'headers' => ['x-content-type-options' => 'nosniff', 'referrer-policy' => 'no-referrer'], 'body' => ''];
        self::assertFalse(self::outcomes([self::URL => $bare])['web-page']);
        $weaker = $bare;
        $weaker['headers']['content-security-policy'] = str_replace(" 'wasm-unsafe-eval'", " 'unsafe-eval'", self::POLICY);
        self::assertFalse(self::outcomes([self::URL => $weaker])['web-page']);
    }

    public function testWebAssemblyOfAnotherTypeFails(): void
    {
        $octets = ['status' => 200, 'headers' => ['content-type' => 'application/octet-stream'], 'body' => "\0asm"];
        self::assertFalse(self::outcomes([self::URL . 'wasm/bakkit_wasm_bg.wasm' => $octets])['web-wasm']);
    }

    public function testACronAddressThatIsNotRunFails(): void
    {
        foreach ([
            ['status' => 200, 'headers' => [], 'body' => "<?php\n// Written by bin/install.php of Bakkit\n"],
            ['status' => 500, 'headers' => [], 'body' => "failed\n"],
            ['status' => 404, 'headers' => [], 'body' => ''],
        ] as $answer) {
            self::assertFalse(self::outcomes([self::URL . 'cron.php' => $answer])['web-cron'], $answer['body']);
        }
        self::assertTrue(self::outcomes([self::URL . 'cron.php' => ['status' => 200, 'headers' => [], 'body' => "ran\n"]])['web-cron']);
    }

    public function testAnythingPrivateThatIsServedFails(): void
    {
        foreach (WebChecks::PRIVATE_PATHS as $path) {
            $served = ['status' => 200, 'headers' => [], 'body' => 'secret'];
            self::assertFalse(self::outcomes([self::URL . $path => $served])['web-private'], $path);
        }
    }

    public function testNoAnswerFailsWithTheReason(): void
    {
        self::assertFalse(self::outcomes([self::URL => 'no answer'])['web-page']);
    }
}
