<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Administrator commands. Command line only: no route performs any of them.
 *
 *   php bin/admin.php accounts
 *   php bin/admin.php reset-claim HANDLE --yes
 *   php bin/admin.php accept-clock --yes
 *
 * reset-claim returns an account to unclaimed under the next epoch: every key
 * and session of the current owner stops working and the next claimant brings
 * a new repository. The old repository is retired, not deleted: its data is
 * kept for deletion_protection_days and removed after that. A closed account
 * becomes claimable again the same way, and for an account whose closure is
 * being carried out the removal goes on. There is no command that undoes a
 * reset.
 *
 * accept-clock lets removal go on after a jump of the host's clock stopped
 * it (ADR 0010, section 9). Check the date of the host first.
 */

use Bakkit\Server\Account\AccountState;
use Bakkit\Server\Account\Services;
use Bakkit\Server\Database;
use Bakkit\Server\Lifecycle\ClockGuard;
use Bakkit\Server\Migrator;
use Bakkit\Server\ServerState;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

$usage = static function (): never {
    fwrite(STDERR, "usage: admin.php accounts | reset-claim HANDLE --yes | accept-clock --yes\n");
    exit(2);
};

try {
    $pdo = Database::connect($config);
    if (!(new Migrator($pdo, new SystemClock(), $serverDir . '/migrations'))->isCurrent()) {
        fwrite(STDERR, "admin command refused: the database schema is not this release's; finish the upgrade with bin/install.php\n");
        exit(1);
    }
    $services = new Services($pdo, new SystemClock(), $config);
    $arguments = array_slice($argv, 1);
    switch ($arguments[0] ?? '') {
        case 'accounts':
            foreach ($services->accounts->all() as $account) {
                printf(
                    "%s alias=\"%s\" state=%s epoch=%d account_id=%s\n",
                    $account->handle,
                    $account->alias,
                    $account->state->value,
                    $account->epoch,
                    bin2hex($account->accountId),
                );
            }
            break;
        case 'reset-claim':
            if (count($arguments) !== 3 || $arguments[2] !== '--yes') {
                $usage();
            }
            $before = $services->accounts->byHandle($arguments[1])?->state;
            $retired = $services->claimReset->reset($arguments[1]);
            echo match (true) {
                $before === AccountState::Closed => "claim reset; the account was closed and can be claimed again\n",
                $retired === null => "the account was not claimed; nothing changed\n",
                $before === AccountState::Purging => 'claim reset; the removal of repository ' . bin2hex($retired) . " goes on\n",
                default => 'claim reset; retired repository ' . bin2hex($retired) . "\n",
            };
            break;
        case 'accept-clock':
            // After the clock guard stopped removal: says the clock is right as it is now.
            if (count($arguments) !== 2 || $arguments[1] !== '--yes') {
                $usage();
            }
            $clock = new SystemClock();
            $guard = new ClockGuard(new ServerState($pdo, $clock), $clock);
            $reason = $guard->suspended();
            $guard->accept();
            echo $reason === null ? "removal was not stopped; the clock mark was set to now\n" : "removal goes on; it was stopped because $reason\n";
            break;
        default:
            $usage();
    }
} catch (Throwable $error) {
    fwrite(STDERR, 'admin command failed: ' . $error->getMessage() . "\n");
    exit(1);
}
