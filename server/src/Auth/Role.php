<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Auth;

/** What a registered key is (ADR 0008, section 2). Stored with the key. */
enum Role: int
{
    case Device = 1;
    case Read = 2;
    case Management = 3;

    /** The session scopes a key of this role may ask for. */
    public function mayOpen(Scope $scope): bool
    {
        return match ($this) {
            self::Device => true,
            self::Read => $scope === Scope::Read,
            self::Management => false,
        };
    }

    public function label(): string
    {
        return match ($this) {
            self::Device => 'device',
            self::Read => 'read',
            self::Management => 'management',
        };
    }

    public function maySignOperations(): bool
    {
        return $this === self::Management;
    }
}
