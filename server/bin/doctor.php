<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/* Runs every hosting check and prints the details. Exit status 1 when one fails. */

use Bakkit\Server\Diagnostics\Diagnostics;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

$failed = false;
foreach ((new Diagnostics($config, new SystemClock(), $serverDir))->all() as $check) {
    $failed = $failed || !$check->passed;
    printf("%s %s: %s\n", $check->passed ? 'PASS' : 'FAIL', $check->name, $check->detail);
}
exit($failed ? 1 : 0);
