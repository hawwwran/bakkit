<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use PDO;

final class Database
{
    /** Format of every DATETIME(6) column: UTC with microseconds. */
    public const TIME_FORMAT = 'Y-m-d H:i:s.u';

    /** @throws \PDOException */
    public static function connect(Config $config): PDO
    {
        $pdo = new PDO($config->databaseDsn, $config->databaseUser, $config->databasePassword, [
            PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
            PDO::ATTR_DEFAULT_FETCH_MODE => PDO::FETCH_ASSOC,
            // Real prepared statements: the server, not string interpolation
            // in the driver, separates SQL from values.
            PDO::ATTR_EMULATE_PREPARES => false,
            PDO::ATTR_STRINGIFY_FETCHES => false,
        ]);
        $pdo->exec("SET time_zone = '+00:00', sql_mode = 'STRICT_ALL_TABLES,NO_ENGINE_SUBSTITUTION'");
        return $pdo;
    }
}
