<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * The cron address (ADR 0014, section 4a). The stub cron.php in the
 * published directory requires this file of the release that `next` or
 * `current` names, with $bakkitBase and $bakkitWebDir set. The answer is
 * one word: ran, upgraded, skipped or failed; why a run failed goes to the
 * server's log, not to whoever called.
 */

use Bakkit\Server\Install\WebCron;
use Bakkit\Server\SystemClock;

ini_set('display_errors', '0');
header('Content-Type: text/plain; charset=utf-8');
header('Cache-Control: no-store');
header('X-Content-Type-Options: nosniff');
if (!isset($bakkitBase, $bakkitWebDir) || !is_string($bakkitBase) || !is_string($bakkitWebDir)) {
    http_response_code(404);
    exit;
}

$serverDir = dirname(__DIR__);
require $serverDir . '/src/bootstrap.php';
// A cron panel that stops listening must not cut a run or an upgrade short,
// nor a time limit meant for pages.
ignore_user_abort(true);
if (function_exists('set_time_limit')) {
    set_time_limit(300);
}

try {
    $base = realpath($bakkitBase);
    $web = realpath($bakkitWebDir);
    if ($base === false || $web === false) {
        throw new RuntimeException("the base $bakkitBase or the published directory $bakkitWebDir does not exist");
    }
    $outcome = (new WebCron($base, $web, (string) realpath($serverDir), new SystemClock()))->run();
} catch (Throwable $error) {
    error_log('bakkit cron: ' . get_class($error) . ': ' . $error->getMessage());
    http_response_code(500);
    $outcome = 'failed';
}
echo $outcome, "\n";
