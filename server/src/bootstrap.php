<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Class loading without Composer: the server has no runtime dependencies, so
 * a production upload needs nothing but these files and PHP itself.
 */
spl_autoload_register(static function (string $class): void {
    $prefix = 'Bakkit\\Server\\';
    if (!str_starts_with($class, $prefix)) {
        return;
    }
    $file = __DIR__ . '/' . str_replace('\\', '/', substr($class, strlen($prefix))) . '.php';
    if (is_file($file)) {
        require $file;
    }
});
