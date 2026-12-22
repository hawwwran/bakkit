<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Admin;

use Bakkit\Server\Account\AccountState;
use Bakkit\Server\Account\Services;
use Bakkit\Server\Clock;
use Bakkit\Server\Config;
use Bakkit\Server\Lifecycle\ClockGuard;
use Bakkit\Server\Migrator;
use Bakkit\Server\ServerState;
use PDO;

/**
 * The administrator's commands. No route performs any of them: they come
 * from `bin/admin.php` on a shell, or from a request the owner uploaded
 * for the cron address on a host without one (ADR 0014, section 4a).
 *
 *   accounts
 *   reset-claim HANDLE --yes
 *   accept-clock --yes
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
final class AdminCommands
{
    public const USAGE = 'accounts | reset-claim HANDLE --yes | accept-clock --yes';

    public function __construct(
        private readonly PDO $pdo,
        private readonly Clock $clock,
        private readonly Config $config,
        private readonly string $migrationsDir,
    ) {
    }

    /**
     * @param list<string> $arguments as on the command line
     * @return string what was done, a line for each thing
     * @throws AdminRefusal when the arguments are no command or the schema is not this release's
     * @throws \RuntimeException when the command fails
     */
    public function run(array $arguments): string
    {
        $command = $arguments[0] ?? '';
        $understood = match ($command) {
            'accounts' => count($arguments) === 1,
            'reset-claim' => count($arguments) === 3 && $arguments[2] === '--yes',
            'accept-clock' => count($arguments) === 2 && $arguments[1] === '--yes',
            default => false,
        };
        if (!$understood) {
            throw new AdminRefusal('usage: ' . self::USAGE, 2);
        }
        if (!(new Migrator($this->pdo, $this->clock, $this->migrationsDir))->isCurrent()) {
            throw new AdminRefusal("the database schema is not this release's; finish the upgrade with bin/install.php, or without a shell with next", 1);
        }
        $services = new Services($this->pdo, $this->clock, $this->config);
        return match ($command) {
            'accounts' => $this->accounts($services),
            'reset-claim' => $this->resetClaim($services, $arguments[1]),
            'accept-clock' => $this->acceptClock(),
        };
    }

    private function accounts(Services $services): string
    {
        $lines = [];
        foreach ($services->accounts->all() as $account) {
            $lines[] = sprintf(
                '%s alias="%s" state=%s epoch=%d account_id=%s%s',
                $account->handle,
                $account->alias,
                $account->state->value,
                $account->epoch,
                bin2hex($account->accountId),
                $services->listed->contains($account) ? '' : ' blocked: not in config.php',
            );
        }
        return implode("\n", $lines);
    }

    private function resetClaim(Services $services, string $handle): string
    {
        $before = $services->accounts->byHandle($handle)?->state;
        $retired = $services->claimReset->reset($handle);
        return match (true) {
            $before === AccountState::Closed => 'claim reset; the account was closed and can be claimed again',
            $retired === null => 'the account was not claimed; nothing changed',
            $before === AccountState::Purging => 'claim reset; the removal of repository ' . bin2hex($retired) . ' goes on',
            default => 'claim reset; retired repository ' . bin2hex($retired),
        };
    }

    /** After the clock guard stopped removal: says the clock is right as it is now. */
    private function acceptClock(): string
    {
        $guard = new ClockGuard(new ServerState($this->pdo, $this->clock), $this->clock);
        $reason = $guard->suspended();
        $guard->accept();
        return $reason === null ? 'removal was not stopped; the clock mark was set to now' : "removal goes on; it was stopped because $reason";
    }
}
