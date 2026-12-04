<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Install;

use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\CronJob;

/**
 * The cron address, `cron.php` in the published directory (ADR 0014,
 * section 4a): a cron run for a hosting whose cron panel calls a URL, and
 * the installation or upgrade that `next` asks for on a host without a
 * shell.
 *
 * Anyone may call it. It reads nothing from the request, runs at most once
 * a minute whoever calls, and does nothing a cron run or the owner's
 * upload has not asked for already: an early run changes no deadline.
 */
final class WebCron
{
    /** The least time between two runs; calls in between are skipped. */
    public const MIN_INTERVAL_SECONDS = 60;
    /** In the base: its time is when the last run began. */
    private const RAN = '.cron-ran';
    /** In the base: held by the run at work. */
    private const LOCK = '.cron-lock';

    public function __construct(
        private readonly string $baseDir,
        private readonly string $webDir,
        private readonly string $releaseDir,
        private readonly Clock $clock,
    ) {
    }

    /**
     * @return 'ran'|'upgraded'|'skipped'
     * @throws InstallError when the installation `next` asks for fails
     * @throws \RuntimeException|\PDOException when the cron run fails
     */
    public function run(): string
    {
        $ran = $this->baseDir . '/' . self::RAN;
        if ($this->ranRecently($ran)) {
            return 'skipped';
        }
        $lock = @fopen($this->baseDir . '/' . self::LOCK, 'c');
        if ($lock === false) {
            throw new \RuntimeException('cannot open ' . $this->baseDir . '/' . self::LOCK);
        }
        try {
            if (!flock($lock, LOCK_EX | LOCK_NB, $busy)) {
                return $busy === 1 ? 'skipped' : throw new \RuntimeException('cannot lock ' . $this->baseDir . '/' . self::LOCK);
            }
            // Again under the lock: a run may have ended since the first look.
            if ($this->ranRecently($ran)) {
                return 'skipped';
            }
            if (!@touch($ran)) {
                throw new \RuntimeException("cannot write $ran");
            }
            $upgraded = $this->installPending();
            CronJob::run(Config::fromFile($this->baseDir . '/config.php'), $this->clock, $this->releaseDir);
            return $upgraded ? 'upgraded' : 'ran';
        } finally {
            fclose($lock);
        }
    }

    private function ranRecently(string $ran): bool
    {
        clearstatcache(true, $ran);
        $last = @filemtime($ran);
        // The file's time is the host's clock; one in the future is from a clock that went back.
        return $last !== false && $last <= time() && time() - $last < self::MIN_INTERVAL_SECONDS;
    }

    /** @throws InstallError */
    private function installPending(): bool
    {
        $pending = Installer::pendingRelease($this->baseDir);
        if ($pending === null) {
            return false;
        }
        // The stub chose this release by `next` a moment ago; a newer `next` is the next call's.
        if ($pending !== $this->releaseDir) {
            throw new InstallError(is_file("$pending/public/cron.php")
                ? "next names $pending, this is $this->releaseDir; the next call takes it"
                : "next names $pending, which has no public/cron.php: the cron address cannot install it");
        }
        Installation::run(Installer::prepare($this->releaseDir, $this->baseDir, $this->webDir), $this->clock, static function (string $line): void {
        });
        return true;
    }
}
