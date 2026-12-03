# Bakkit

Backup for personal Linux machines: a native Rust desktop client, a PHP server
for ordinary shared hosting, and a browser recovery application. Files are
encrypted on the client; the server stores ciphertext only. License:
AGPL-3.0-or-later.

**State: early implementation.** The repository format and its cryptography
exist as a tested library, and the server has accounts, sessions and device
keys with a client for them; there is no upload or user interface yet, so
nothing here backs up a real machine. [PROGRESS.md](PROGRESS.md) says what
exists, what was verified and what is next.

## Where things are

| Path | Content |
|---|---|
| `documents/bakkit-plan-v0.4-en/bakkit-plan/` | The specification this implementation follows |
| `crates/` | Rust workspace: `core`, `protocol`, `agent`, `platform-linux`, `desktop`, `cli`, `wasm` |
| `server/` | PHP server (API, migrations, cron, admin command line tools) |
| `web/` | Browser recovery application (TypeScript, worker, WASM) |
| `dev/` | Local Docker stack: nginx, PHP-FPM, MariaDB, cron runner |
| `fixtures/` | Protocol examples, signed-message examples and format v1 known-answer vectors with their independent PHP implementation |
| `scripts/` | `verify`, `build-web`, `check-dependency-age`, `browser-probe` |
| `docs/` | ADRs, gates, MUST checklist, traceability, API draft, evidence |
| `packaging/flatpak/` | Flatpak manifests (so far the M0 portal spike) |

## Working on it

Prerequisites: Docker with Compose, rustup, Node.js with npm, PHP with
Composer, Python 3, curl, jq and Google Chrome. rustup installs the pinned
toolchain from `rust-toolchain.toml` on first use.

```bash
cargo install -j 2 --root .tools --locked wasm-bindgen-cli --version 0.2.130
(cd web && npm ci)
(cd server && composer install)

scripts/verify --milestone M2 --automated-only   # every automated check up to M2
docker compose -f dev/compose.yaml up -d --build # long-running dev stack on http://127.0.0.1:18480
docker compose -f dev/compose.yaml exec php php /srv/bakkit/server/bin/migrate.php
```

The project is built on a desktop that runs other things, so it is kept
small: `.cargo/config.toml` limits cargo to two compiler jobs and two test
threads, `scripts/verify` runs under one memory cap without swap (6 GiB,
`BAKKIT_MEMORY_MAX` changes it) and every container of the dev stack has a
memory limit.

Dependencies are pinned exactly and must be at least 14 days old when chosen;
see [docs/adr/0002-toolchain-and-dependency-pinning.md](docs/adr/0002-toolchain-and-dependency-pinning.md).
After changing a dependency run `scripts/check-dependency-age --hold-back`.
