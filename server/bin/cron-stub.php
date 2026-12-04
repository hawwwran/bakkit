<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Prints the stub cron.php for the published directory of a host without a
 * shell (ADR 0014, section 4a), to be uploaded once with the first release
 * and `next`. The base is given relative to the published directory, so the
 * stub needs no path the uploader cannot see:
 *
 *   php bin/cron-stub.php ../../bakkit cron.php
 *
 * for the published directory ~/public_html/bakkit and the base ~/bakkit.
 * Without FILE it prints the stub.
 *
 * The first installation replaces it with the same stub naming the base by
 * its full path.
 */

use Bakkit\Server\Install\Installer;

if (PHP_SAPI !== 'cli') {
    http_response_code(404);
    exit;
}
require dirname(__DIR__) . '/src/bootstrap.php';

// On Windows the path may come with backslashes; the host takes slashes only.
$base = str_replace('\\', '/', $argv[1] ?? '');
$out = $argv[2] ?? null;
if ($base === '' || str_starts_with($base, '/') || preg_match('/\A[A-Za-z]:|\0/', $base) === 1 || count($argv) > 3) {
    fwrite(STDERR, "usage: cron-stub.php RELATIVE-PATH-OF-THE-BASE-FROM-THE-PUBLISHED-DIRECTORY [FILE]\n");
    exit(2);
}
$stub = Installer::cronStub($base);
// Into FILE byte for byte: a shell's redirection may re-encode it (Windows PowerShell writes UTF-16).
if ($out === null) {
    echo $stub;
} elseif (file_put_contents($out, $stub) !== strlen($stub)) {
    fwrite(STDERR, "cannot write $out\n");
    exit(1);
}
