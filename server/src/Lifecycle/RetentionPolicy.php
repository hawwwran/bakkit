<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

/**
 * The normal history of one file (ADR 0010, section 2): which of its
 * versions stay without anyone asking. A pure function of the server's
 * record: receive times, commit numbers and whether a version is a
 * deletion. Client clocks, file times and client settings are not inputs.
 *
 * Commit numbers order the versions, as they do for a restore; the time of
 * receipt only says which window a version belongs to. A server clock that
 * stepped back between two commits therefore cannot make the older of them
 * the file's last version.
 *
 * Times are microseconds since the Unix epoch.
 */
final class RetentionPolicy
{
    public const VERSIONS_PER_WINDOW = 10;
    public const WINDOW_SECONDS = 86400;
    public const HORIZON_DAYS = 30;

    private const WINDOW = self::WINDOW_SECONDS * 1_000_000;
    private const HORIZON = self::HORIZON_DAYS * 86400 * 1_000_000;

    /**
     * @param int $origin when the repository was created: windows are counted from here
     * @param list<array{seq: int, at: int, tombstone: bool, leaving?: bool}> $versions
     *        every version of the file that still has a row. `leaving` marks
     *        one whose removal the owner asked for: it is no candidate for
     *        the normal history, and it still counts as existing.
     * @return array<int, true> keyed by the `seq` of the versions in the normal history
     */
    public static function retained(int $origin, int $now, array $versions): array
    {
        $candidates = array_values(array_filter($versions, static fn (array $v): bool => !($v['leaving'] ?? false)));
        usort($candidates, static fn (array $a, array $b): int => $a['seq'] <=> $b['seq']);
        if ($candidates === []) {
            return [];
        }

        $currentWindow = intdiv($now - $origin, self::WINDOW);
        $horizon = $now - self::HORIZON;
        $kept = [];
        $recent = [];
        $lastOfWindow = [];
        $anchor = null;
        $lastContent = null;
        foreach ($candidates as $version) {
            // A version from after `now` (the clock went back) counts as recent.
            $window = min(intdiv($version['at'] - $origin, self::WINDOW), $currentWindow);
            if ($window === $currentWindow) {
                $recent[] = $version['seq'];
            } else {
                $lastOfWindow[$window] = $version;
            }
            if ($version['at'] <= $horizon) {
                $anchor = $version['seq'];
            }
            if (!$version['tombstone']) {
                $lastContent = $version['seq'];
            } elseif ($version['at'] > $horizon && $lastContent !== null) {
                // The content a deletion ended stays for the horizon after it.
                $kept[$lastContent] = true;
            }
        }
        foreach (array_slice($recent, -self::VERSIONS_PER_WINDOW) as $seq) {
            $kept[$seq] = true;
        }
        foreach ($lastOfWindow as $version) {
            if ($version['at'] > $horizon) {
                $kept[$version['seq']] = true;
            }
        }
        if ($anchor !== null) {
            $kept[$anchor] = true;
        }

        // The latest version says what the file is now. A deletion older
        // than the horizon with nothing left before it says nothing anyone
        // needs: the file is gone either way.
        $latest = $candidates[count($candidates) - 1];
        $loneOldDeletion = $latest['tombstone'] && $latest['at'] <= $horizon && count($versions) === 1;
        if ($loneOldDeletion) {
            unset($kept[$latest['seq']]);
        } else {
            $kept[$latest['seq']] = true;
        }
        return $kept;
    }
}
