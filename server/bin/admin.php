<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Administrator commands. Command line only: no route performs any of them.
 *
 *   php bin/admin.php accounts
 *   php bin/admin.php reset-claim HANDLE --yes
 *
 * reset-claim returns an account to unclaimed under the next epoch: every key
 * and session of the current owner stops working and the next claimant brings
 * a new repository. The old repository is retired, not deleted; its data
 * stays under deletion protection. There is no command that undoes a reset.
 */

use Bakkit\Server\Account\Services;
use Bakkit\Server\Database;
use Bakkit\Server\SystemClock;

require __DIR__ . '/common.php';

$usage = static function (): never {
    fwrite(STDERR, "usage: admin.php accounts | reset-claim HANDLE --yes\n");
    exit(2);
};

try {
    $services = new Services(Database::connect($config), new SystemClock(), $config);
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
            $retired = $services->claimReset->reset($arguments[1]);
            echo $retired === null
                ? "the account was not claimed; nothing changed\n"
                : 'claim reset; retired repository ' . bin2hex($retired) . "\n";
            break;
        default:
            $usage();
    }
} catch (Throwable $error) {
    fwrite(STDERR, 'admin command failed: ' . $error->getMessage() . "\n");
    exit(1);
}
