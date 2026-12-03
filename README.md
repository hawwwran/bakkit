# Bakkit

Backup for personal Linux machines: a native Rust desktop client, a PHP server
for ordinary shared hosting, and a browser recovery application. Files are
encrypted on the client; the server stores ciphertext only. License:
AGPL-3.0-or-later.

**State: early implementation.** Nothing here backs up or restores files yet.
[PROGRESS.md](PROGRESS.md) says what exists, what was verified and what is
next.

## Where things are

| Path | Content |
|---|---|
| `documents/bakkit-plan-v0.4-en/bakkit-plan/` | The specification this implementation follows |
| `crates/` | Rust workspace: `core`, `protocol`, `agent`, `platform-linux`, `desktop`, `cli`, `wasm` |
| `server/` | PHP server (API, migrations, cron, admin command line tools) |
| `web/` | Browser recovery application (TypeScript, worker, WASM) |
| `dev/` | Local Docker stack: nginx, PHP-FPM, MariaDB, cron runner |
| `scripts/` | `verify`, `build-web`, `check-dependency-age` |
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

scripts/verify --milestone M0 --automated-only   # every automated M0 check
docker compose -f dev/compose.yaml up -d --build # long-running dev stack on http://127.0.0.1:18480
docker compose -f dev/compose.yaml exec php php /srv/bakkit/server/bin/migrate.php
```

Builds are capped at two parallel jobs (`-j 2`) in every script.

Dependencies are pinned exactly and must be at least 14 days old when chosen;
see [docs/adr/0002-toolchain-and-dependency-pinning.md](docs/adr/0002-toolchain-and-dependency-pinning.md).
After changing a dependency run `scripts/check-dependency-age --hold-back`.
