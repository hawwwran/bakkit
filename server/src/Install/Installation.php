<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Install;

use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;

/**
 * Installs a release, or moves an installation to it (ADR 0014, sections 3
 * and 4): what bin/install.php does from a shell, and the cron address when
 * `next` names a release. Run again, it finishes what an interrupted run
 * left undone.
 */
final class Installation
{
    /**
     * @param \Closure(string): void $say one line of what was done
     * @return Config the installation's configuration
     * @throws InstallError
     */
    public static function run(Installer $installer, Clock $clock, \Closure $say): Config
    {
        $installer->lock();
        try {
            return self::install($installer, $clock, $say);
        } finally {
            $installer->unlock();
        }
    }

    /**
     * @param \Closure(string): void $say
     * @throws InstallError
     */
    private static function install(Installer $installer, Clock $clock, \Closure $say): Config
    {
        $installer->verifyFiles();
        $version = trim((string) @file_get_contents($installer->releaseDir . '/VERSION'));
        $say('release ' . ($version === '' ? 'without a VERSION file' : $version) . ' in ' . $installer->releaseDir);
        $before = $installer->currentRelease();
        $say(match ($before) {
            null => 'a new installation',
            $installer->releaseDir => 'this release is installed already; finishing it',
            default => "upgrading from $before",
        });

        $conflicts = $installer->conflicts();
        if ($conflicts !== []) {
            throw new InstallError('these files were not put there by Bakkit; move them away or choose another --web-dir: ' . implode(', ', $conflicts));
        }

        if (!is_file($installer->configPath())) {
            $installer->writeConfig();
            $say('wrote ' . $installer->configPath() . ' with a new server_id');
        } else {
            $say('kept ' . $installer->configPath());
        }
        try {
            $config = Config::fromFile($installer->configPath());
        } catch (ConfigError $error) {
            throw new InstallError($installer->configPath() . ': ' . $error->getMessage());
        }
        if ($config->publishedDir !== null && realpath($config->publishedDir) !== $installer->webDir) {
            throw new InstallError('config.php records the published directory ' . $config->publishedDir . ', not ' . $installer->webDir);
        }
        $installer->ensureStorage($config);
        $say('storage in ' . $config->storageDir . ', the database in ' . $config->databasePath);

        $say('copied ' . $installer->copyPage() . ' files of the page into ' . $installer->webDir);

        try {
            $setup = new DatabaseSetup($config, $clock, $installer->releaseDir);
            $say($setup->migrate());
            try {
                foreach ($setup->syncAccounts() as $line) {
                    $say($line);
                }
            } catch (ConfigError $error) {
                // The schema is this release's by now: stopping here would leave
                // the release before it refusing every request.
                $say('accounts were not changed: ' . $error->getMessage());
            }
        } catch (\Throwable $error) {
            throw new InstallError('database: ' . $error->getMessage());
        }

        $installer->activate();
        $say('the published directory and the tools in ' . $installer->baseDir . ' now run this release');
        return $config;
    }
}
