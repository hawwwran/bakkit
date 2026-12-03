<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Http\Request;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class RequestTest extends TestCase
{
    #[DataProvider('deployments')]
    public function testPathIsRelativeToTheDeploymentDirectory(string $scriptName, string $uri, string $path): void
    {
        $request = Request::fromGlobals([
            'REQUEST_METHOD' => 'get',
            'REQUEST_URI' => $uri,
            'SCRIPT_NAME' => $scriptName,
        ]);
        self::assertSame('GET', $request->method);
        self::assertSame($path, $request->path);
    }

    /** @return array<string, array{string, string, string}> */
    public static function deployments(): array
    {
        return [
            'domain root' => ['/index.php', '/api/v1/health', '/api/v1/health'],
            'query string ignored' => ['/index.php', '/api/v1/health?x=1', '/api/v1/health'],
            'subdirectory' => ['/apps/bakkit/index.php', '/apps/bakkit/api/v1/health', '/api/v1/health'],
            'similar prefix is not the subdirectory' => [
                '/apps/bakkit/index.php', '/apps/bakkit-old/api/v1/health', '/apps/bakkit-old/api/v1/health',
            ],
            'percent-encoded' => ['/index.php', '/api/v1/%68ealth', '/api/v1/health'],
        ];
    }
}
