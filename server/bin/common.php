<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Shared start-up of the command line tools. They are for the administrator
 * and for cron; none of them is reachable over HTTP.
 */

use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;

if (PHP_SAPI !== 'cli') {
    http_response_code(404);
    exit;
}

$serverDir = dirname(__DIR__);
require $serverDir . '/src/bootstrap.php';

try {
    // $bakkitConfig is set by the stubs bin/install.php writes (ADR 0014).
    $config = Config::fromFile($bakkitConfig ?? (getenv('BAKKIT_CONFIG') ?: $serverDir . '/config/config.php'));
} catch (ConfigError $error) {
    fwrite(STDERR, 'configuration error: ' . $error->getMessage() . "\n");
    exit(2);
}
