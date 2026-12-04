<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Runs every hosting check and prints the details. Exit status 1 when one fails.
 *
 *   php bin/doctor.php [--url https://example.org/bakkit/]
 *
 * With --url it also asks the server the way a browser does: the API, the
 * page's security headers, the type of the WebAssembly, and that nothing
 * private is handed out (ADR 0014, section 3).
 */

use Bakkit\Server\Diagnostics\Diagnostics;
use Bakkit\Server\Diagnostics\WebChecks;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

$url = getopt('', ['url:'])['url'] ?? null;
$checks = (new Diagnostics($config, new SystemClock(), $serverDir))->all();
if (is_string($url)) {
    array_push($checks, ...WebChecks::overHttp($url)->all());
}
$failed = false;
foreach ($checks as $check) {
    $failed = $failed || !$check->passed;
    printf("%s %s: %s\n", $check->passed ? 'PASS' : 'FAIL', $check->name, $check->detail);
}
exit($failed ? 1 : 0);
