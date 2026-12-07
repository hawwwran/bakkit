<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Install;

use Bakkit\Server\Admin\AdminCommands;
use Bakkit\Server\Admin\AdminRefusal;
use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\CronJob;
use Bakkit\Server\Database;

/**
 * The cron address, `cron.php` in the published directory (ADR 0014,
 * section 4a): a cron run for a hosting whose cron panel calls a URL, and
 * on a host without a shell the installation or upgrade that `next` asks
 * for and the administrator's command that `admin-request` asks for.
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
    /** In the base: an administrator's command the owner uploaded, as `bin/admin.php` takes it. */
    public const ADMIN_REQUEST = 'admin-request';
    /** In the base: what became of each request, the newest last. */
    public const ADMIN_RESULT = 'admin-result';
    /** A request younger than this may still be on its way up: it waits for a later call. */
    public const ADMIN_REQUEST_SETTLES_SECONDS = 10;
    /** A request is one short line; a longer upload is refused, not cut. */
    private const ADMIN_REQUEST_BYTES = 1024;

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
            $config = Config::fromFile($this->baseDir . '/config.php');
            // Before cron: removal that `accept-clock` lets go on goes on in this run.
            try {
                $this->carryOutAdminRequest($config);
            } catch (\RuntimeException $error) {
                // A request that cannot be taken or recorded does not stop cron.
                error_log('bakkit cron: administrator\'s request: ' . $error->getMessage());
            }
            CronJob::run($config, $this->clock, $this->releaseDir);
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

    /**
     * The request is taken out of the way before it runs, so that no call
     * carries it out twice, not even after a run that was cut short: one
     * found taken is recorded as interrupted and not run again.
     */
    private function carryOutAdminRequest(Config $config): void
    {
        $request = "$this->baseDir/" . self::ADMIN_REQUEST;
        $taken = "$request.taken";
        if (is_file($taken)) {
            // Aside first: a record that cannot be written is not tried at every call.
            $interrupted = "$request.interrupted";
            if (!@rename($taken, $interrupted)) {
                throw new \RuntimeException("cannot move $taken aside");
            }
            $this->recordAdmin($this->oneLine($this->readRequest($interrupted)), 'interrupted before its outcome was kept; not carried out again');
            @unlink($interrupted);
        }
        clearstatcache(true, $request);
        $uploaded = @filemtime($request);
        // The file's time is the host's clock, like the time it is compared
        // with; one in the future is from a clock that went back, and waits not.
        if ($uploaded === false || ($uploaded <= time() && time() - $uploaded < self::ADMIN_REQUEST_SETTLES_SECONDS)) {
            return;
        }
        if (!@rename($request, $taken)) {
            throw new \RuntimeException("cannot take $request");
        }
        $upload = $this->readRequest($taken);
        $line = $this->oneLine($upload);
        try {
            if (strlen($upload) > self::ADMIN_REQUEST_BYTES) {
                throw new AdminRefusal('the request is longer than ' . self::ADMIN_REQUEST_BYTES . ' bytes');
            }
            $commands = new AdminCommands(Database::connect($config), $this->clock, $config, "$this->releaseDir/migrations");
            $outcome = $commands->run(explode(' ', $line));
        } catch (AdminRefusal $refusal) {
            $outcome = 'refused: ' . $refusal->getMessage();
        } catch (\Throwable $error) {
            // Whatever ended the command is kept for the owner, who reads
            // admin-result and not the server's log, and cron still runs.
            $outcome = 'failed: ' . $error->getMessage();
        }
        $this->recordAdmin($line, $outcome);
        if (!@unlink($taken)) {
            throw new \RuntimeException("cannot remove $taken: the next call records the request as interrupted");
        }
    }

    /** Enough of the upload to tell a request from a longer one. */
    private function readRequest(string $path): string
    {
        return (string) @file_get_contents($path, false, null, 0, self::ADMIN_REQUEST_BYTES + 1);
    }

    /** Its record takes one line, whatever the upload held. */
    private function oneLine(string $upload): string
    {
        return trim((string) preg_replace('/\s+/', ' ', $upload));
    }

    private function recordAdmin(string $request, string $outcome): void
    {
        $result = "$this->baseDir/" . self::ADMIN_RESULT;
        $entry = sprintf("== %s %s\n%s\n", gmdate('Y-m-d\TH:i:s\Z', $this->clock->now()->getTimestamp()), $request, $outcome);
        // The list of accounts is the owner's to read, not the other users'
        // of the host: the file is closed to them before anything is in it.
        if ((!is_file($result) && !@touch($result)) || !@chmod($result, 0600)) {
            throw new \RuntimeException("cannot keep $result to its owner");
        }
        if (@file_put_contents($result, $entry, FILE_APPEND | LOCK_EX) === false) {
            throw new \RuntimeException("cannot write $result");
        }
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
