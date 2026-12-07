<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * The development stack's database for scripts/verify and the checks that
 * use scripts/lib/dev-stack.mjs, read through the PHP container on
 * standard input:
 *
 *   php -- query 'SELECT ...'   tab-separated rows, no header
 *   php -- dump                 every row of every table, every value as hex
 */

require '/srv/bakkit/server/src/bootstrap.php';

$pdo = Bakkit\Server\Database::connect(Bakkit\Server\Config::fromFile((string) getenv('BAKKIT_CONFIG')));
$mode = $argv[1] ?? '';
if ($mode === 'query' && isset($argv[2])) {
    foreach ($pdo->query($argv[2])->fetchAll(PDO::FETCH_NUM) as $row) {
        echo implode("\t", array_map(static fn (mixed $value): string => (string) $value, $row)), "\n";
    }
} elseif ($mode === 'dump') {
    $tables = $pdo->query("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")->fetchAll(PDO::FETCH_COLUMN);
    foreach ($tables as $table) {
        foreach ($pdo->query('SELECT * FROM "' . str_replace('"', '""', (string) $table) . '"')->fetchAll() as $row) {
            echo $table;
            foreach ($row as $column => $value) {
                echo "\t", $column, '=', $value === null ? 'NULL' : bin2hex((string) $value);
            }
            echo "\n";
        }
    }
} else {
    fwrite(STDERR, "usage: php -- query SQL | dump\n");
    exit(2);
}
