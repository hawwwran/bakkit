<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Front controller. In development this directory is the published one; on
 * a host, bin/install.php writes a stub into the published directory that
 * requires this file (ADR 0014). Configuration, source, migrations and
 * storage stay outside the published directory either way.
 */

use Bakkit\Server\App;
use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Response;
use Bakkit\Server\SystemClock;

$serverDir = dirname(__DIR__);
require $serverDir . '/src/bootstrap.php';

ini_set('display_errors', '0');

try {
    // $bakkitConfig is set by the stub bin/install.php writes into the
    // published directory (ADR 0014); in development it is the environment.
    $configPath = $bakkitConfig ?? (getenv('BAKKIT_CONFIG') ?: $serverDir . '/config/config.php');
    $config = Config::fromFile($configPath);
    $response = (new App($config, new SystemClock(), $serverDir))->handle(Request::fromGlobals($_SERVER));
} catch (ConfigError $error) {
    // Fail closed: a server with a broken configuration serves nothing,
    // and the reason goes to the server log, not to the client.
    error_log('bakkit: ' . $error->getMessage());
    $response = Response::error(503, 'SERVER_MISCONFIGURED');
} catch (Throwable $error) {
    error_log('bakkit: ' . get_class($error) . ': ' . $error->getMessage());
    $response = Response::error(500, 'INTERNAL_ERROR');
}
$response->send();
