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
 *       [--database-dsn 'mysql:host=localhost;dbname=bakkit;charset=utf8mb4'
 *        --database-user bakkit --database-password-file /home/me/bakkit-db-password]
 *
 * The database options are needed the first time only, when config.php is
 * written; the password may come from BAKKIT_DATABASE_PASSWORD instead of a
 * file. Run again, it finishes what an interrupted run left undone.
 */

use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Diagnostics\Diagnostics;
use Bakkit\Server\Diagnostics\WebChecks;
use Bakkit\Server\Install\DatabaseSetup;
use Bakkit\Server\Install\InstallError;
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

$options = getopt('', ['base:', 'web-dir:', 'url:', 'database-dsn:', 'database-user:', 'database-password-file:']);
$option = static fn (string $name): ?string => is_string($options[$name] ?? null) ? $options[$name] : null;
$base = $option('base');
$web = $option('web-dir');
if ($base === null || $web === null) {
    fwrite(STDERR, "usage: install.php --base DIR --web-dir DIR [--url URL] [--database-dsn DSN --database-user USER [--database-password-file FILE]]\n");
    exit(2);
}

try {
    $installer = Installer::prepare($releaseDir, $base, $web);
    $installer->lock();
    $version = trim((string) @file_get_contents($installer->releaseDir . '/VERSION'));
    $say('release ' . ($version === '' ? 'without a VERSION file' : $version) . ' in ' . $installer->releaseDir);
    $before = $installer->currentRelease();
    $say($before === null ? 'a new installation' : ($before === $installer->releaseDir ? 'this release is installed already; finishing it' : "upgrading from $before"));

    $conflicts = $installer->conflicts();
    if ($conflicts !== []) {
        $fail('these files were not put there by Bakkit; move them away or choose another --web-dir: ' . implode(', ', $conflicts));
    }

    if (!is_file($installer->configPath())) {
        $dsn = $option('database-dsn');
        $user = $option('database-user');
        if ($dsn === null || $user === null) {
            $fail($installer->configPath() . ' does not exist yet: give --database-dsn and --database-user');
        }
        $passwordFile = $option('database-password-file');
        if ($passwordFile !== null) {
            $password = @file_get_contents($passwordFile);
            if ($password === false) {
                $fail("cannot read $passwordFile");
            }
            $password = rtrim($password, "\r\n");
        } elseif (getenv('BAKKIT_DATABASE_PASSWORD') !== false) {
            $password = (string) getenv('BAKKIT_DATABASE_PASSWORD');
        } else {
            $fail('give the database password with --database-password-file or BAKKIT_DATABASE_PASSWORD');
        }
        $installer->writeConfig($dsn, $user, $password);
        $say('wrote ' . $installer->configPath() . ' with a new server_id');
    } else {
        $say('kept ' . $installer->configPath());
    }
    try {
        $config = Config::fromFile($installer->configPath());
    } catch (ConfigError $error) {
        $fail($installer->configPath() . ': ' . $error->getMessage());
    }
    if ($config->publishedDir !== null && realpath($config->publishedDir) !== $installer->webDir) {
        $fail('config.php records the published directory ' . $config->publishedDir . ', not ' . $installer->webDir);
    }
    $installer->ensureStorage($config);
    $say('storage in ' . $config->storageDir);

    $say('copied ' . $installer->copyPage() . ' files of the page into ' . $installer->webDir);

    try {
        $setup = new DatabaseSetup($config, new SystemClock(), $installer->releaseDir);
        $say($setup->migrate());
        foreach ($setup->syncAccounts() as $line) {
            $say($line);
        }
    } catch (Throwable $error) {
        $fail('database: ' . $error->getMessage());
    }

    $installer->activate();
    $say('the published directory and the tools in ' . $installer->baseDir . ' now run this release');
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
$say('schedule every five minutes in the cron panel: ' . PHP_BINARY . ' ' . $installer->baseDir . '/cron.php');
if ($failed) {
    $say('installed, but a check failed: see above, then run ' . PHP_BINARY . ' ' . $installer->baseDir . '/doctor.php');
    exit(1);
}
$say('done');
