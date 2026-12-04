<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use PDO;

/**
 * Every statement of the server's database (see Database).
 *
 * execute() binds what it is given with the type it has. PDO's own binds
 * every value as TEXT, and where no column with numeric affinity is
 * compared, as in `MAX(x) < ?`, SQLite sorts every integer before every
 * TEXT whatever the numbers.
 *
 * fetch() and fetchColumn() read one row and close the cursor; more rows
 * come from fetchAll(). A statement left open after one row holds a read
 * snapshot, and when its connection then writes, after another connection
 * has committed, SQLite refuses at once with "database is locked" instead
 * of waiting.
 */
final class Statement extends \PDOStatement
{
    private bool $rowRead = false;

    protected function __construct()
    {
    }

    /** @param ?array<int|string, mixed> $params */
    public function execute(?array $params = null): bool
    {
        foreach ($params ?? [] as $key => $value) {
            $this->bindValue(is_int($key) ? $key + 1 : $key, $value, match (true) {
                $value === null => PDO::PARAM_NULL,
                is_int($value), is_bool($value) => PDO::PARAM_INT,
                default => PDO::PARAM_STR,
            });
        }
        $this->rowRead = false;
        return parent::execute();
    }

    public function fetch(int $mode = PDO::FETCH_DEFAULT, int $cursorOrientation = PDO::FETCH_ORI_NEXT, int $cursorOffset = 0): mixed
    {
        return $this->oneRow(fn (): mixed => parent::fetch($mode, $cursorOrientation, $cursorOffset));
    }

    public function fetchColumn(int $column = 0): mixed
    {
        return $this->oneRow(fn (): mixed => parent::fetchColumn($column));
    }

    /** @param \Closure(): mixed $read */
    private function oneRow(\Closure $read): mixed
    {
        if ($this->rowRead) {
            throw new \LogicException('one row per execute(): read more rows with fetchAll()');
        }
        $this->rowRead = true;
        try {
            return $read();
        } finally {
            $this->closeCursor();
        }
    }
}
