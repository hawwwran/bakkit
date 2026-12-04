<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

final class Paths
{
    /** Whether `$path` is `$directory` or below it; both resolved already. */
    public static function isWithin(string $path, string $directory): bool
    {
        return $path === $directory || str_starts_with($path . '/', rtrim($directory, '/') . '/');
    }
}
