# Bakkit

Backup for personal Linux machines: a native Rust desktop client, a PHP server
for ordinary shared hosting, and a browser recovery application. Files are
encrypted on the client; the server stores ciphertext only. License:
AGPL-3.0-or-later.

**State: early implementation.** The repository format and its cryptography
exist as a tested library; the server has accounts, sessions, device keys,
uploads with signed commits, quota and a reconciler, and removes a version
or a closed account only after a delay of 14 to 30 days in which the owner
can take the removal back. On the desktop there is a background agent that
backs selected folders up as they change, and a window on top of it for
setting a device up, choosing folders, seeing what is and is not backed up,
restoring, and reviewing or taking back removals, with a tray icon and
notifications. Automatic thinning of old versions is implemented and
switched off until its windows are confirmed
([docs/gates.md](docs/gates.md), G1). The server also serves a recovery
page: with the server's address, the account name and the recovery words a
browser shows the files and their history, downloads and exports them, and
closes the account or takes a closure back, without a device or an
installed program. The program is built as a Flatpak and the server as a
ZIP for shared hosting ([docs/deploy.md](docs/deploy.md)). Neither the
window nor the recovery page has been checked in real desktop sessions, in
browsers other than Chrome or by its owner, so this is not ready to be the
backup of a real machine.
[PROGRESS.md](PROGRESS.md) says what exists, what was verified and what is
next. What Bakkit protects against, and where that protection ends, is in
[docs/threat-model.md](docs/threat-model.md).

## Where things are

| Path | Content |
|---|---|
| `documents/bakkit-plan-v0.4-en/bakkit-plan/` | The specification this implementation follows |
| `crates/` | Rust workspace: `core`, `protocol`, `client`, `agent`, `platform-linux`, `desktop`, `cli`, `wasm` |
| `server/` | PHP server (API, migrations, cron, admin command line tools) |
| `web/` | Browser recovery application (TypeScript, worker, WASM) |
| `dev/` | Local Docker stack: nginx, PHP-FPM with the SQLite database on a volume, cron runner |
| `fixtures/` | Protocol examples, signed-message examples and format v1 known-answer vectors with their independent PHP implementation |
| `scripts/` | `verify`; the builds `build-web`, `build-server-zip`, `build-flatpak`; `sbom` (licenses, notices, SBOMs); the checks `check-dependency-age`, `check-server-dump`, `browser-probe`, `browser-flows`, `hosting-checks`, `stress`, `soak`, `rebuild-in-container`; `export-icons`, `x11-close-request` |
| `assets/` | The approved icon, its PNG exports and the tray icons |
| `docs/` | ADRs, gates, MUST checklist, threat model, traceability, API draft, evidence |
| `packaging/flatpak/` | The Flatpak manifest, and the M0 portal spike's |
| `packaging/linux/` | The launcher's desktop entry, the AppStream metadata and a per-user install script |
| `packaging/server/` | What the server ZIP adds: `.htaccess` and `INSTALL.txt` |
| `packaging/licenses/` | License texts for the third-party notices |

## Working on it

Prerequisites: Docker with Compose, rustup, Node.js with npm, PHP with
Composer, Python 3, curl, jq, unzip, openssl, `dbus-daemon`, `busctl`, ImageMagick, `desktop-file-validate`,
Xvfb, xdotool and Google Chrome. rustup installs the pinned
toolchain from `rust-toolchain.toml` on first use.

```bash
cargo install -j 2 --root .tools --locked wasm-bindgen-cli --version 0.2.130
(cd web && npm ci)
(cd server && composer install)

scripts/verify --milestone M9 --automated-only   # every automated check up to M9; its 5 GiB export needs about 15 GiB of free disk
docker compose -f dev/compose.yaml up -d --build # long-running dev stack on http://127.0.0.1:18480
docker compose -f dev/compose.yaml exec php php /srv/bakkit/server/bin/migrate.php
```

Against the dev stack, with dummy data (`target/debug/bakkit` after
`cargo build -p bakkit-cli`; `bakkit` alone prints the usage):

```bash
bakkit claim   --allow-loopback-http --state ~/.local/state/bakkit-dev http://127.0.0.1:18480 > words.txt
bakkit backup  --allow-loopback-http --state ~/.local/state/bakkit-dev http://127.0.0.1:18480 ~/some/directory < words.txt
bakkit history --allow-loopback-http http://127.0.0.1:18480 < words.txt
bakkit restore --allow-loopback-http http://127.0.0.1:18480 /tmp/restored < words.txt
bakkit status  --allow-loopback-http http://127.0.0.1:18480 < words.txt
bakkit remove-version --allow-loopback-http http://127.0.0.1:18480 <version id from history> < words.txt
bakkit recall  --allow-loopback-http http://127.0.0.1:18480 <version id> < words.txt
```

`claim` prints the words before it sends the claim; its exit status says
whether the claim was made. `backup` records no deletion for a directory
that is empty while its last backup had files (an unmounted drive looks like
that) unless it is run with `--empty-is-deleted`. `remove-version` and
`close-account` remove nothing: they start the server's delay, `history` and
`status` show when it ends, and `recall` and `cancel-closure` take them back
until then ([ADR 0010](docs/adr/0010-history-and-protected-deletion.md)).
`devices` lists the account's device keys with their versions in the
history, `revoke-device` shuts one out, and `enroll` lets a machine back up
into an account it did not claim, or again after its key was revoked. A
state directory belongs to the one account it was first used for; one
from before this rule, to the account that next takes its key, and a key
revoked in it is replaced in a new state directory. What
to do when a device or the words are stolen is in
[docs/deploy.md](docs/deploy.md).

The background agent ([ADR 0011](docs/adr/0011-background-agent.md)) backs
selected folders up as they change. It keeps the device's keys in a vault
under a secret of the desktop's keyring and nowhere else, so it needs a
session with a keyring; without one it sets nothing up and says so.

```bash
bakkit-desktop --setup --allow-loopback-http --alias desk http://127.0.0.1:18480 > words.txt
bakkit-desktop --background &            # one per session; a second start ends at once
bakkit agent add-root ~/some/directory
bakkit agent status                      # state, folders, what is waiting, what it has to say
bakkit agent quit
```

Without `--background` the same program opens its window
([ADR 0012](docs/adr/0012-desktop-window.md)), and everything above is done
in it instead: setup, folders, restore, removals and their recall. Closing
the window leaves Bakkit backing up; Quit, in Settings and in the tray's
menu, ends it. A second start shows the window of the first.

```bash
bakkit-desktop --allow-loopback-http     # the window; the flag only for a server on this computer
packaging/linux/install-user             # launcher entry and icons below ~/.local, for trying it in a session
```

The window is usable from the keyboard alone. It is not usable with a
screen reader: the toolkit has no support for one yet
([docs/gates.md](docs/gates.md), G9).

The recovery page ([ADR 0013](docs/adr/0013-browser-recovery.md)) is what
the server answers at its address: http://127.0.0.1:18480/ on the dev stack
after `scripts/build-web`. It asks for the account name and the recovery
words and keeps the keys in memory only, until Lock or 15 minutes without
input. Files can be previewed, downloaded one by one, or exported as ZIP
archives: straight into one file where the browser can write into a file
(Chrome and Edge on a desktop), as independent archives of at most 256 MiB
everywhere else. Recalling a version, keeping it, closing the account and
cancelling a closure take the words again. `?lang=en` and `?lang=cs`
choose the language.

Its state is in `$XDG_STATE_HOME/bakkit`. A folder that is missing, empty
or unreadable is reported and records no deletion until `bakkit agent
confirm-empty-root` says the files are gone; changes made while the server
cannot be reached wait encrypted in a bounded spool.

The project is built on a desktop that runs other things, so it is kept
small: `.cargo/config.toml` limits cargo to two compiler jobs and two test
threads, `scripts/verify` runs under one memory cap without swap (6 GiB,
`BAKKIT_MEMORY_MAX` changes it) and every container of the dev stack has a
memory limit.

Dependencies are pinned exactly and must be at least 14 days old when chosen;
see [docs/adr/0002-toolchain-and-dependency-pinning.md](docs/adr/0002-toolchain-and-dependency-pinning.md).
After changing a dependency run `scripts/check-dependency-age --hold-back`.
