<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Installs this release on a host, or moves an installation to it (ADR 0014,
 * docs/deploy.md). From a shell, or once as a command of the hosting's cron
 * panel:
 *
 *   php bin/install.php --base /home/me/bakkit --web-dir /home/me/public_html/bakkit
 *       [--url https://example.org/bakkit/]
 *
 * The first run writes config.php with a new server_id and creates the
 * SQLite database in the base. Run again, it finishes what an interrupted
 * run left undone. On a host without a shell the cron address does the same
 * (ADR 0014, section 4a).
 */

use Bakkit\Server\Diagnostics\Diagnostics;
use Bakkit\Server\Diagnostics\WebChecks;
use Bakkit\Server\Install\InstallError;
use Bakkit\Server\Install\Installation;
use Bakkit\Server\Install\Installer;
use Bakkit\Server\SystemClock;

if (PHP_SAPI !== 'cli') {
    http_response_code(404);
    exit;
}
$releaseDir = dirname(__DIR__);
require $releaseDir . '/src/bootstrap.php';

$say = static function (string $line): void {
    echo 'install: ', $line, "\n";
};
$fail = static function (string $reason): never {
    fwrite(STDERR, "install failed: $reason\n");
    exit(1);
};

$options = getopt('', ['base:', 'web-dir:', 'url:']);
$option = static fn (string $name): ?string => is_string($options[$name] ?? null) ? $options[$name] : null;
$base = $option('base');
$web = $option('web-dir');
if ($base === null || $web === null) {
    fwrite(STDERR, "usage: install.php --base DIR --web-dir DIR [--url URL]\n");
    exit(2);
}

try {
    $installer = Installer::prepare($releaseDir, $base, $web);
    $config = Installation::run($installer, new SystemClock(), $say);
} catch (InstallError $error) {
    $fail($error->getMessage());
}

$checks = (new Diagnostics($config, new SystemClock(), $installer->releaseDir))->all();
$url = $option('url');
if ($url !== null) {
    array_push($checks, ...WebChecks::overHttp($url)->all());
}
$failed = false;
foreach ($checks as $check) {
    // Cron runs once the line below is scheduled; until then it cannot have.
    $waiting = !$check->passed && $check->name === 'cron' && $check->detail === Diagnostics::CRON_NEVER_RAN;
    $failed = $failed || (!$check->passed && !$waiting);
    printf("%s %s: %s\n", $check->passed ? 'PASS' : ($waiting ? 'WAIT' : 'FAIL'), $check->name, $check->detail);
}
$say('schedule every 15 minutes or more often in the cron panel: ' . PHP_BINARY . ' ' . $installer->baseDir . '/cron.php'
    . ($url === null ? ', or a call of cron.php at the page\'s address' : ', or a call of ' . rtrim($url, '/') . '/cron.php'));
if ($failed) {
    $say('installed, but a check failed: see above, then run ' . PHP_BINARY . ' ' . $installer->baseDir . '/doctor.php');
    exit(1);
}
$say('done');
