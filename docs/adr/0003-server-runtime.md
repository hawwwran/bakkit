# ADR 0003: PHP server without runtime dependencies

Status: accepted (2026-12-03). The database parts (MariaDB or MySQL, the
named lock of the migrator, migrations safe to run again) are superseded by
[ADR 0015](0015-sqlite.md).

## Context

Production is ordinary shared hosting: no root, no Docker, no Composer or npm
on the host, sometimes no shell. The observed target runs PHP 8.5.13 with
Sodium and OpenSSL 1.1.1w.

## Decision

- The server has no runtime Composer dependencies. `server/src/bootstrap.php`
  registers a small class loader, so an upload of `server/` is complete as it
  is. Composer is used for development tools only (PHPUnit).
- Only `server/public/index.php` is inside the published directory. Source,
  configuration, migrations, command line tools and storage stay outside it.
- Configuration is a PHP file returning an array (`config/config.php`, or the
  path in `BAKKIT_CONFIG`). `Bakkit\Server\Config` validates it; an invalid or
  missing file makes every request fail with 503 `SERVER_MISCONFIGURED`.
  `deletion_protection_days` outside 14 to 30 is a configuration error.
- Migrations are PHP files returning a list of SQL statements, applied in
  number order under a named SQL lock. DDL commits implicitly on MariaDB and
  MySQL, so every statement must be safe to run again and a half-applied
  migration is repaired by running the migrator once more.
- The first migration run binds the database to the configured `server_id`.
  A configuration whose `server_id` differs from the stored one does not
  serve: health answers unavailable and cron refuses to run. Routes that read
  or write the database arrive with M2 and go through the same check. The
  capabilities document is static and does not open the database.
- The server does not use the OpenSSL extension. Signatures go through Sodium
  and the server never decrypts backup content. A unit test fails when
  `openssl_*` appears in the server source. This is the "old OpenSSL
  compatible" profile of plan section 12: no dependence on OpenSSL at all.
- Server time comes from a `Clock` interface, so lifecycle tests can inject
  time. Client-supplied times never become server time.
- Supported and tested: PHP 8.5 with SQLite 3.46.1 (the development image) and
  3.53.1 (the owner's host), ADR 0015; MariaDB 10.11 with InnoDB until then.
  Doctor accepts SQLite from 3.37 on. Other versions are not claimed until
  tested (gate G2).

## Public surface so far

`GET /api/v1/capabilities` and `GET /api/v1/health`. Health answers `ok` or
`unavailable` and nothing else; the details of each check go to the
administrator through `php bin/doctor.php`.
