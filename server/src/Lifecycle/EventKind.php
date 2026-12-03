<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Lifecycle;

/** What a row of `lifecycle_events` reports (ADR 0010, section 10). */
enum EventKind: int
{
    /** Several versions left the normal history in one retention run. */
    case VersionsScheduled = 1;
    case RemovalRequested = 2;
    case VersionRecalled = 3;
    case HoldReleased = 4;
    /** Several versions passed their deadline and are being removed. */
    case VersionsCollected = 5;
    case ClosureScheduled = 6;
    case ClosureCancelled = 7;
    case PurgeStarted = 8;
    case AccountClosed = 9;
    case RepositoryQuarantined = 10;
    case RepositoryPurged = 11;
    /** Versions on their way out that the normal history needs again. */
    case VersionsRestored = 12;

    public function label(): string
    {
        return match ($this) {
            self::VersionsScheduled => 'versions_scheduled',
            self::RemovalRequested => 'removal_requested',
            self::VersionRecalled => 'version_recalled',
            self::HoldReleased => 'hold_released',
            self::VersionsCollected => 'versions_collected',
            self::ClosureScheduled => 'closure_scheduled',
            self::ClosureCancelled => 'closure_cancelled',
            self::PurgeStarted => 'purge_started',
            self::AccountClosed => 'account_closed',
            self::RepositoryQuarantined => 'repository_quarantined',
            self::RepositoryPurged => 'repository_purged',
            self::VersionsRestored => 'versions_restored',
        };
    }
}
