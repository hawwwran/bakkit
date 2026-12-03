<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use PHPUnit\Framework\TestCase;

/** Rules about the server source that hosting compatibility depends on. */
final class SourceRulesTest extends TestCase
{
    /**
     * The target host ships OpenSSL 1.1.1 and the server must not depend on
     * any particular OpenSSL: signatures go through Sodium, and the server
     * never decrypts backup content at all.
     */
    public function testServerSourceDoesNotUseTheOpensslExtension(): void
    {
        $offenders = [];
        foreach (self::sourceFiles() as $file) {
            if (preg_match('/\bopenssl_[a-z0-9_]+\s*\(|\bOPENSSL_[A-Z0-9_]+\b/', (string) file_get_contents($file)) === 1) {
                $offenders[] = $file;
            }
        }
        self::assertSame([], $offenders);
    }

    public function testEverySourceFileDeclaresStrictTypesAndItsLicense(): void
    {
        $files = self::sourceFiles();
        self::assertNotEmpty($files);
        foreach ($files as $file) {
            $head = (string) file_get_contents($file, length: 200);
            self::assertStringContainsString('SPDX-License-Identifier: AGPL-3.0-or-later', $head, $file);
            self::assertStringContainsString('declare(strict_types=1);', $head, $file);
        }
    }

    /** @return list<string> */
    private static function sourceFiles(): array
    {
        $serverDir = dirname(__DIR__, 2);
        $files = [];
        foreach (['src', 'bin', 'public', 'migrations'] as $dir) {
            $iterator = new \RecursiveIteratorIterator(new \RecursiveDirectoryIterator($serverDir . '/' . $dir));
            foreach ($iterator as $file) {
                if ($file->isFile() && $file->getExtension() === 'php') {
                    $files[] = $file->getPathname();
                }
            }
        }
        sort($files);
        return $files;
    }
}
