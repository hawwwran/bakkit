# ADR 0002: Toolchain and dependency pinning

Status: accepted (2026-12-03).

## Decision

1. Every toolchain, dependency, container image and CI action is pinned to an
   exact version, with a lock file where the ecosystem has one.
2. Nothing is used that was published less than 14 days before it was chosen,
   transitive dependencies included. A newer release may only be taken after
   the owner agrees to that specific release.
3. `scripts/check-dependency-age` enforces rule 2 for `Cargo.lock`,
   `web/package-lock.json` and `server/composer.lock`. With `--check-yanked`
   it also fails on yanked crates that `scripts/dependency-exceptions.toml`
   does not accept. `scripts/verify` runs it.

Cargo cannot resolve with a minimum release age, so too-new crates are held
back after resolving: `scripts/check-dependency-age --hold-back`. npm installs
use `npm install --before=<date>`. Composer packages are pinned in
`composer.json` when a transitive release is too new.

## Pinned on 2026-12-03 (newest allowed publish date: 2026-11-19)

| What | Pin | Published | Note |
|---|---|---|---|
| Rust | 1.100.0 | 2026-11-12 | 1.100.1 (2026-11-27) was too new |
| Rust targets | `x86_64-unknown-linux-gnu`, `wasm32-unknown-unknown` | | |
| PHP (dev image) | `php:8.5.12-fpm@sha256:baf3ea13...f875f0` | 2026-11-06 | target host runs 8.5.13; every 8.5.13 image was too new |
| MariaDB (dev image) | `mariadb:10.11.18@sha256:8020e05c...e61008` | 2026-08-18 | removed on 2026-12-04: the server uses SQLite (ADR 0015) |
| nginx (dev image) | `nginx:1.30.6-alpine@sha256:901e593c...287d0a` | 2026-11-13 | |
| PHPUnit | 13.4.7 | 2026-11-13 | `nikic/php-parser` held at 5.9.0 (5.10.0 was 5 days old) |
| TypeScript | 7.0.2 | 2026-07-08 | |
| wasm-bindgen (crate and CLI) | 0.2.130 | 2026-10-30 | CLI installed with `--locked` into `.tools/` |
| actions/checkout | v7.0.1, commit `3d3c42e5` | 2026-07-20 | |
| actions/upload-artifact | v7.0.2, commit `cf430e03` | 2026-10-07 | |

Full digests are in `dev/compose.yaml` and `dev/docker/php.Dockerfile`; direct
crate versions are in the root `Cargo.toml`.

## Pinned on 2026-12-07 for the rebuild container (newest allowed: 2026-11-23)

| What | Pin | Published | Note |
|---|---|---|---|
| Debian (rebuild image) | `debian:trixie-20261104-slim@sha256:a72b4433...63b6b2` | 2026-11-05 | `trixie-20261123-slim` was 13 days old |
| Debian packages | the snapshot archive at `20261104T000000Z` | 2026-11-04 | the image's date; apt checks the archive's signatures |
| rustup | 1.29.3, SHA-256 `b1c8cb14...6c55` | 2026-11-03 | the toolchain and wasm-bindgen are the table's above |

The full digest and checksum are in `dev/docker/rebuild.Dockerfile`.

## Accepted exception

`pin-project-lite` 0.2.17 is a yanked release. On 2026-12-02 its author yanked
0.2.7 to 0.2.18 in favour of 0.2.19, which makes the macro reject some unsound
inputs. tokio needs at least 0.2.11, so the choice was between a yanked
release and one that was a day old. 0.2.17 generates the same code for inputs
that were already valid; it is held until 0.2.19 is 14 days old on
2026-12-16, when the exception's `review_after` date makes the check fail
until someone moves to 0.2.19 and deletes the entry.

## Consequences

- The dev stack tests PHP 8.5.12, one patch release behind the target host.
  Real-host behaviour is covered by the manual check `M0-HOST-PROBE` and later
  by P06.
- `scripts/check-dependency-age` needs network access to the registries.
