<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use PDO;

/**
 * The server's SQLite database: one file in a private directory (ADR 0015).
 *
 * Every transaction begins IMMEDIATE, taking the database's one write lock
 * at once. That lock is what `FOR UPDATE` row locks were under MySQL: a
 * transaction that reads and then writes sees no other writer in between,
 * and never has to upgrade a read lock, which SQLite cannot wait for. Reads
 * outside a transaction go on beside it (write-ahead log).
 *
 * Tables are STRICT. IDs, hashes, keys and signatures are byte strings
 * stored as TEXT, because PHP binds every string as TEXT; the BINARY
 * collation compares them byte for byte. A BLOB never equals a TEXT, so
 * such a value must never be bound or written as a BLOB literal. Ranges
 * that MySQL's unsigned types enforced are CHECK constraints, so a counter
 * still cannot go below zero.
 */
final class Database
{
    /** Format of every time column that is not Unix seconds: UTC with microseconds. */
    public const TIME_FORMAT = 'Y-m-d H:i:s.u';

    /** STRICT tables came with 3.37. */
    public const MIN_SQLITE_VERSION = '3.37.0';

    /** How long a statement waits for another connection's write lock. */
    private const BUSY_TIMEOUT_SECONDS = 30;

    /**
     * Opens the database file, which must exist: a mistyped path must not
     * become a new, empty server. Only DatabaseSetup (install.php and
     * migrate.php) creates it.
     *
     * @throws \PDOException
     */
    public static function connect(Config $config, bool $create = false): PDO
    {
        $pdo = PDO::connect('sqlite:' . $config->databasePath, null, null, [
            \Pdo\Sqlite::ATTR_OPEN_FLAGS => \Pdo\Sqlite::OPEN_READWRITE | ($create ? \Pdo\Sqlite::OPEN_CREATE : 0),
            PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
            PDO::ATTR_DEFAULT_FETCH_MODE => PDO::FETCH_ASSOC,
            PDO::ATTR_STRINGIFY_FETCHES => false,
            PDO::ATTR_TIMEOUT => self::BUSY_TIMEOUT_SECONDS,
            PDO::ATTR_STATEMENT_CLASS => [Statement::class, []],
            \Pdo\Sqlite::ATTR_TRANSACTION_MODE => \Pdo\Sqlite::TRANSACTION_MODE_IMMEDIATE,
        ]);
        $pdo->exec('PRAGMA journal_mode = WAL');
        // A commit is on disk before the client hears of it.
        $pdo->exec('PRAGMA synchronous = FULL');
        return $pdo;
    }
}
