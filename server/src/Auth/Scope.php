<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Auth;

/** What a session token may do. Backup includes everything read allows. */
enum Scope: int
{
    case Backup = 1;
    case Read = 2;

    public static function fromName(string $name): ?self
    {
        return match ($name) {
            'backup' => self::Backup,
            'read' => self::Read,
            default => null,
        };
    }

    public function name(): string
    {
        return match ($this) {
            self::Backup => 'backup',
            self::Read => 'read',
        };
    }

    public function covers(self $required): bool
    {
        return $this === $required || $this === self::Backup;
    }
}
