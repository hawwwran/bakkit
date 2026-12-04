# ADR 0015: One SQLite file instead of a database server

Status: accepted (2026-12-04). Supersedes the database parts of ADR 0003
and the lock order of ADR 0009, section 5.

## Context

Until now the server needed MySQL or MariaDB: a database, a user and a
password that the hosting's panel hands out and `install.php` was given.
The owner asked whether Bakkit could do without the hosting's database.
They want an installation that brings everything it needs, with nothing
to set up in the panel first.

What a database server gave Bakkit:

- row locks (`FOR UPDATE`), so that transactions on different accounts
  run side by side;
- a named lock for the migrator (`GET_LOCK`);
- unsigned integer types, which keep a counter from going below zero.

A server holds a handful of accounts and is written by one cron run and
a few PHP processes at a time. Writers running side by side are worth
little at that size.

SQLite on the owner's host (FreeBSD, PHP-FPM 8.5.13, probed on
2026-12-04 with a throwaway script that was removed afterwards):

- SQLite 3.53.1 with the write-ahead log;
- `flock()` works between PHP-FPM processes;
- PHP runs as the user that owns the FTP uploads.

8 requests ran 200 transactions each, then 10 ran 1000 each, spread over
the host's 6 FPM processes. Each transaction began IMMEDIATE, read a
counter and wrote it back. No update was lost and `integrity_check`
answered `ok`. No transaction had to be retried, and the longest wait for
the write lock was 2.2 s.

## Decision

### 1. The database is a file

The configuration names it with an absolute path: `'database' => ['path'
=> '/abs/path/bakkit.sqlite']`. `install.php` puts it in
`<base>/database/` (mode 0700) and refuses a path inside the published
directory, like the storage directory. The directory has to be writable,
because SQLite keeps its write-ahead log and shared-memory index beside the
file.

Every request and cron run opens the file with `OPEN_READWRITE` and
without `OPEN_CREATE`. A mistyped path then fails every request (health
answers `unavailable`, the API 500), and never starts an empty new server. Only `install.php` and `migrate.php` create the file,
and only while the storage directory holds no object: a missing database
beside existing objects, or beside an object directory that cannot be
read, is a lost database and needs the administrator. A new file gets
mode 0600, which SQLite passes on to its write-ahead log.

The database must be on a local filesystem. The write-ahead log uses
shared memory and does not work over NFS. `doctor` checks that the
journal mode is `wal`, that SQLite is at least 3.37 and that the file is
outside the published directory.

### 2. One writer at a time

Every transaction begins `IMMEDIATE` (`Pdo\Sqlite::ATTR_TRANSACTION_MODE`):
it takes the database's write lock at once, and holds it until it commits
or rolls back. That lock replaces each row lock of ADR 0009 and ADR 0010:

- "under the account's lock" now means inside a transaction;
- `Accounts::lock()` only reads the row, inside that transaction.

A transaction that reads and then writes sees no other writer in between.
It never has to upgrade a read lock, which SQLite would refuse instead of
waiting for. Two transactions cannot deadlock, so the lock order of ADR
0009, section 5 has nothing left to order. A second writer waits for the
lock for at most 30 seconds (`PDO::ATTR_TIMEOUT`, SQLite's busy timeout).
Reads outside a transaction do not wait: the write-ahead log serves them
the last committed state. An API request is not only reads, though: it
counts itself in `rate_limits` first, so every request waits behind a
writer, and one that waits longer than the busy timeout answers 500.
Migrations and cron batches are kept short for that reason.

A read that leaves its statement open keeps a read snapshot. When its
connection later writes, after another connection has committed, SQLite
answers "database is locked" at once instead of waiting. `Statement`
therefore closes the cursor after `fetch()` and `fetchColumn()` and
allows one row per `execute()`. More rows come from `fetchAll()`.

Commits use `synchronous = FULL`: a commit is on disk before the client
hears of it, as with InnoDB's default.

### 3. Types

Tables are `STRICT`, so a value of the wrong type is an error, not a
conversion.

- IDs, hashes, keys and signatures are byte strings stored as `TEXT`.
  PHP binds every string as TEXT, and the BINARY collation compares them
  byte for byte. A BLOB never equals a TEXT, so no such value may be
  bound or written as a BLOB literal. The server's usage row is
  `CAST(zeroblob(16) AS TEXT)`.
- Ranges that unsigned types and `ENUM` enforced are `CHECK` constraints.
  A counter still cannot go below zero.
- `Statement::execute()` binds integers as integers and null as null.
  PDO binds every value as TEXT, and in a comparison without a column's
  affinity, `MAX(x) < ?` for one, SQLite orders every integer before every
  TEXT.
- The SQL that only MySQL had is rewritten:
  - `ON DUPLICATE KEY UPDATE` becomes `ON CONFLICT ... DO UPDATE`;
  - `INSERT IGNORE` becomes `INSERT OR IGNORE`;
  - a multi-table `UPDATE` becomes `UPDATE ... FROM`;
  - `DELETE ... LIMIT` deletes the rowids of a subquery;
  - `<=>` becomes `IS`.
  - A duplicate key is error 19 with "UNIQUE constraint failed".

### 4. Migrations

DDL in SQLite is transactional. The migrator applies all pending
migrations and records them in one IMMEDIATE transaction, which is also
what keeps two migrators apart. A failed migration leaves the schema as it
was, so the rule of ADR 0003 that every statement must be safe to run
again is gone, and so is the test of a half-applied migration. A
migration that waits for another connection's write waits like any other
writer (MigratorTest).

The four migrations were rewritten in their final shape, not changed by
new ones. No installation of the MySQL schema exists outside the
development stack, so nothing is migrated from MySQL. The MigratorTest
case that upgraded a MySQL schema from before the lifecycle went with
them; docs/evidence/required-tests.toml records why.

## Consequences

- Installing needs PHP with `pdo_sqlite` (bundled with PHP, on by
  default), a writable directory outside the web root and nothing from the
  hosting's panel. `install.php` loses its `--database-*` options.
- Backing up the server means the database and the storage directory.
  A copy of the database's files is consistent only while nothing writes;
  `VACUUM INTO` makes one that is, from PHP alone (docs/deploy.md). The
  hosting's database backups no longer cover anything.
- Writes are serialised across all accounts. The probe shows the margin
  for a personal server. A server for many busy accounts would want a
  database server again, which this ADR does not offer.
- The development stack has no database container. `scripts/verify` and
  `scripts/browser-flows` read the database through
  `scripts/lib/dev-database.php` in the PHP container. The copy that C07
  searches is a dump of every row as hex plus the database directory with
  its write-ahead log.
