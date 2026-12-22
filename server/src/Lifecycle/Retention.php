<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

use Bakkit\Server\Account\Accounts;
use Bakkit\Server\Account\AccountState;
use Bakkit\Server\Account\ListedHandles;
use Bakkit\Server\ServerState;
use PDO;

/**
 * Cron's walk through the files of every active account (ADR 0010,
 * section 2): versions the policy no longer counts to the normal history
 * become pending. Nothing here removes anything, and a run that stops
 * anywhere is continued by the next one: what a file needs is computed from
 * its rows and the clock, not from what an earlier run remembered.
 *
 * An account whose closure is pending is passed over: closure freezes its
 * history as it is. So is one the configuration does not list.
 */
final class Retention
{
    private const CURSOR = 'retention_cursor';

    /** @param ?\Closure(string): void $step called after each file inside the transaction; tests stop there to stand in for a crash */
    public function __construct(
        private readonly PDO $pdo,
        private readonly bool $enabled,
        private readonly Accounts $accounts,
        private readonly ListedHandles $listed,
        private readonly VersionLifecycle $versions,
        private readonly Events $events,
        private readonly ServerState $state,
        private readonly ?\Closure $step = null,
    ) {
    }

    /**
     * @param int $rowBudget version rows to look at in this run
     * @return array{versions_scheduled: int, versions_restored: int}
     */
    public function run(int $rowBudget = 20000): array
    {
        $done = ['versions_scheduled' => 0, 'versions_restored' => 0];
        if (!$this->enabled) {
            return $done;
        }
        $cursor = explode(':', $this->state->get(self::CURSOR) ?? '');
        [$repository, $file] = count($cursor) === 2 ? [(string) hex2bin($cursor[0]), (string) hex2bin($cursor[1])] : ['', ''];
        // A file with one version has nothing to prune, unless that version
        // is a deletion that nothing needs any more.
        $select = $this->pdo->prepare(sprintf(
            "SELECT repository_id, file_id, COUNT(*) AS versions, MAX(kind) AS last_kind
               FROM (SELECT repository_id, file_id, kind FROM versions
                      WHERE state <> 'purging' AND (repository_id > ? OR (repository_id = ? AND file_id > ?))
                      ORDER BY repository_id, file_id LIMIT %d) page
              GROUP BY repository_id, file_id ORDER BY repository_id, file_id",
            $rowBudget,
        ));
        $select->execute([$repository, $repository, $file]);
        $files = $select->fetchAll();
        $seen = (int) array_sum(array_column($files, 'versions'));

        $byRepository = [];
        foreach ($files as $index => $row) {
            // The page may have cut the last file short, so it is looked at whatever it showed.
            if ((int) $row['versions'] > 1 || (int) $row['last_kind'] !== 1 || $index === count($files) - 1) {
                $byRepository[(string) $row['repository_id']][] = (string) $row['file_id'];
            }
        }
        foreach ($byRepository as $repositoryId => $fileIds) {
            foreach ($this->review((string) $repositoryId, $fileIds) as $name => $count) {
                $done[$name] += $count;
            }
        }

        $last = $files === [] ? null : $files[count($files) - 1];
        $this->state->set(
            self::CURSOR,
            $seen < $rowBudget || $last === null ? '' : bin2hex((string) $last['repository_id']) . ':' . bin2hex((string) $last['file_id']),
        );
        return $done;
    }

    /**
     * @param list<string> $fileIds
     * @return array{versions_scheduled: int, versions_restored: int}
     */
    private function review(string $repositoryId, array $fileIds): array
    {
        $owner = $this->pdo->prepare('SELECT account_id FROM repositories WHERE repository_id = ?');
        $owner->execute([$repositoryId]);
        $accountId = $owner->fetchColumn();
        $done = ['versions_scheduled' => 0, 'versions_restored' => 0];
        if ($accountId === false) {
            return $done;
        }
        $this->pdo->beginTransaction();
        try {
            $account = $this->accounts->lock((string) $accountId);
            if ($account === null || !$this->listed->contains($account) || $account->state !== AccountState::Active || $account->repositoryId !== $repositoryId) {
                $this->pdo->rollBack();
                return $done;
            }
            $scheduled = [];
            foreach ($fileIds as $fileId) {
                $changes = $this->versions->review($repositoryId, $fileId);
                foreach ($changes['schedule'] as $change) {
                    $eligibleAt = $this->versions->schedule($repositoryId, $change['seq'], $change['reason']);
                    if ($eligibleAt !== 0) {
                        $scheduled[$change['reason']->value] = [
                            'count' => ($scheduled[$change['reason']->value]['count'] ?? 0) + 1,
                            'eligible_at' => $eligibleAt,
                        ];
                    }
                }
                foreach ($changes['retain'] as $seq) {
                    $done['versions_restored'] += (int) $this->versions->retain($repositoryId, $seq);
                }
                if ($this->step !== null) {
                    ($this->step)('file-reviewed');
                }
            }
            // One line per run and reason, however many versions it was.
            foreach ($scheduled as $reason => $sum) {
                $this->events->record(
                    $account->accountId,
                    $repositoryId,
                    EventKind::VersionsScheduled,
                    Reason::from($reason),
                    versionCount: $sum['count'],
                    eligibleAt: $sum['eligible_at'],
                );
                $done['versions_scheduled'] += $sum['count'];
            }
            if ($done['versions_restored'] > 0) {
                $this->events->record($account->accountId, $repositoryId, EventKind::VersionsRestored, versionCount: $done['versions_restored']);
            }
            $this->pdo->commit();
            return $done;
        } catch (\Throwable $error) {
            if ($this->pdo->inTransaction()) {
                $this->pdo->rollBack();
            }
            throw $error;
        }
    }
}
