# ADR 0014: How the server and the desktop program are delivered and upgraded

Status: accepted (M8)

## Context

The server goes to ordinary shared PHP hosting: no root, no Docker, no
Composer or npm, sometimes no shell, a cron panel that runs a command
(plan section 12, ADR 0003). The desktop program goes to Debian and Ubuntu
first, as a Flatpak with a signed repository and stable and beta channels
(plan section 14). Both are upgraded while people depend on them: a
device may be in the middle of an upload when the server is replaced, and
the program's keys, folder grants, roots, spool and local state have to
survive its own update (P01, P05).

## Decision

### 1. What is delivered

| | What | Built by |
|---|---|---|
| server | `bakkit-server-<version>.zip` | `scripts/build-server-zip` |
| desktop | the Flatpak `com.hawwwran.bakkit` in an OSTree repository, branches `stable` and `beta` | `scripts/build-flatpak` |

Nothing else is a release. Neither part downloads or runs code of its own
after it is installed: the server fetches nothing and installs only a
release its owner put beside it (section 4a), and the program shows
nothing that replaces itself. Updates of the program come from Flatpak and
the desktop's software manager; the program never writes into `/app`.

### 2. The server ZIP

One directory, `bakkit-server-<version>/`:

| What | Holds |
|---|---|
| the release | `src/`, `bin/`, `migrations/`, `public/index.php` (the front controller), `public/cron.php` (the cron address), `config/config.example.php`, `VERSION`, `INSTALL.txt`, `LICENSE`, and `SHA256SUMS` with the hash of every other file |
| `web/` in it | the recovery page as `scripts/build-web` makes it and the `.htaccess`, which `install.php` copies into the published directory |

The directory is put on the host as it is, below a private directory;
nothing of it is published where it lies. Not in it: tests, `vendor/`
(PHPUnit is the only Composer package and a development tool), `tools/`,
anything of Node or Rust's build. The server needs no Composer package at
run time (ADR 0003), so the ZIP is complete as it is.

The ZIP is reproducible: entries sorted by name, every time stamp the
commit's time (`SOURCE_DATE_EPOCH`), every file 0644, no owner or extra
fields, deflate at a fixed level. The WebAssembly is built with the cargo
home and the source tree remapped to `/cargo` and `/bakkit`
(`scripts/build-web`), so its panic messages name no directory of the
computer that built it. Two builds of the same tree are the same bytes, and
so are two builds of a commit from clones in different directories with
different cargo homes, under different umasks, time zones and locales
(C.UTF-8); the verifier checks both. On another system, a pinned Debian 13
container with a C library, zlib, Node.js and Python of its own
(`scripts/rebuild-in-container`), commit `ff2154d` gave the same bytes as
the build here on 2026-12-07. Python's deflate comes from the system's
zlib, so that was the part most likely to differ. Another computer has not
been tried.

### 3. Installation on a host

The host holds a private directory chosen at installation (`~/bakkit` in
the examples) and the published directory of the page:

```
~/bakkit/                       private: never under the web server's root
    config.php                  written once at installation, kept across upgrades
    storage/                    the objects, mode 0700
    database/                   the SQLite database (ADR 0015), mode 0700
    releases/<name>/            each release as it was unpacked
    current                     the directory of the release that runs
    next                        while an upload waits: the name of the release to install (section 4a)
    cron.php, doctor.php,       stubs: the release's tool of that name
    admin.php, migrate.php
    .htaccess                   denies everything, for a base below a published directory
~/public_html/bakkit/           published: the release's web/
    index.php                   stub: the release's front controller
    cron.php                    stub: the cron address (section 4a)
    .htaccess, index.html, ...
```

`current` is the only place that names the release that runs. The stubs
pass the path of `config.php` and require the file of that name from the
release `current` names, which they read on every run: an opcode cache
that keeps a stub for a few seconds, or until the PHP process ends, still
follows an upgrade. Every file is written to a temporary name and renamed,
so a request sees the old release or the new one, never a mixture.

`php ~/bakkit/releases/<version>/bin/install.php --base ~/bakkit
--web-dir ~/public_html/bakkit` installs, run once from a shell or from the
cron panel:

- without `config.php`: writes `config.php` with a new `server_id`,
  `storage_dir` and the database's path under the base, mode 0600; makes
  `storage/` and `database/` with 0700 and creates the SQLite database
  (ADR 0015);
- copies the page into the published directory;
- runs the migrations, then writes `current` and the stubs;
- runs `doctor` and prints the cron line (`php ~/bakkit/cron.php`) and
  the address the page answers at.

It never overwrites an existing `config.php` or a file of the site that
Bakkit did not put there, never changes a `server_id`, and refuses a base,
a release, a `storage_dir` or a database inside the published directory.
`doctor` checks the same, and two things more: Sodium by verifying a real
signature (ADR 0003), and, with `--url`, the server as the browser sees it:
health, the security headers of the page, `application/wasm`, and that
`config.php`, the storage and the release's source cannot be fetched.
It also checks the database: SQLite 3.37 or newer, the write-ahead log,
outside the published directory.

`.htaccess` is for Apache and the servers that read it (LiteSpeed): it
routes `api/` to `index.php`, sets the page's Content-Security-Policy and
the other headers of the development server, the type of `.wasm`, and
denies everything that begins with a dot. Without `mod_rewrite` the API
answers 404 and `doctor --url` says so; without `mod_headers` the page has
no CSP and `doctor --url` fails. For nginx the same rules are in
`docs/deploy.md`. A subdirectory needs nothing more: the page and the API
take their base from the request (`SCRIPT_NAME`).

### 4. Upgrading the server

Unpack the new release into `releases/<new>/` beside the old one and run
its `install.php` with the same base: it finds `config.php`, copies the
new page, runs the migrations, points `current` at the new release, runs
`doctor`. The old release stays until it is removed by hand, and is what a
failed upgrade goes back to as long as the schema did not change.

A request is served only by code that expects the schema the database has.
Every route that touches the database compares the two once per request
and otherwise answers 503 `SERVER_UPGRADING` with `Retry-After`. So,
between the migration and the switch, the old code refuses
the new schema, and a client does what it does with any 503: asks again,
then tries again in its next round (ADR 0011). An upload cut off in the
middle is finished or started again by the client: objects are content
addressed and idempotent, and a commit is one transaction (ADR 0009).
Migrations run in one transaction (ADR 0015); an interrupted upgrade is
finished by running `install.php` again.

Migrations never touch a deadline: `eligible_at`, a closure's
`removal_not_before` and the protection days recorded with them keep
their values, and a configuration read later cannot shorten them (ADR
0010). Going back to an older release after a migration is not offered;
the runbook says to back the database up before an upgrade.

### 4a. A host without a shell: the cron address

Some hosts offer FTP and a cron panel that calls a URL, and nothing that
runs a command. For them the published directory has a second stub,
`cron.php`, written by `install.php` like `index.php`. Called over HTTP,
it does three things:

- **A cron run**, the same as `php ~/bakkit/cron.php`. The address takes
  no input and answers one word: `ran`, `upgraded`, `skipped` or
  `failed`. Why a run failed goes to the server's log. Anyone may call
  it: a run does only what the next scheduled run would do, at most once
  a minute whoever calls, and one run at a time; calls in between answer
  `skipped`. An early run moves no deadline: every deadline is measured
  by the server's clock (ADR 0010), not by the runs. A side effect is
  that anyone who calls the address keeps the heartbeat fresh that
  `doctor` checks; the panel's job can be missing without the check
  noticing.
- **An installation that the owner asked for.** The owner uploads a
  release into `releases/<name>/` and then the file `next`, which holds
  `<name>`, last. While `next` names a release, the stub runs it instead
  of the one `current` names, which reports a `next` that names nothing
  it can run. Before anything else it checks every file
  against the release's `SHA256SUMS`, which `scripts/build-server-zip`
  writes, so an upload that stopped half-way is not installed. The check
  runs in the uploaded release itself: it catches an upload cut short,
  not one changed on purpose, which needs the FTP password anyway. It then
  does what `install.php` does (section 3 and 4: the same code), removes
  `next` and runs cron. A failed check or step leaves `next` where it is
  and answers `failed`, and every call tries again; meanwhile cron does
  not run, which `doctor` reports. An installation by `install.php` from
  a shell removes a `next` that waits, so that an older upload is not
  installed over it.
- **An administrator's command that the owner asked for.** The owner
  uploads `admin-request` into the base, holding one command the way
  `bin/admin.php` takes it: `accounts`, `reset-claim HANDLE --yes` or
  `accept-clock --yes` (the same code, `server/src/Admin`). Under the
  lock, after an installation `next` asked for and before cron, a file at
  least ten seconds old (not one still being uploaded) is renamed out of
  the way and only then carried out, so no call runs it twice; one that a
  call cut short left renamed is recorded as interrupted and not run
  again. What became of each request is appended to `admin-result` in the
  base, mode 0600: the output, or `refused:` or `failed:` with the reason.
  As with `next`, only someone who can write the base can ask; the address
  reads nothing from the HTTP request.

The first installation goes the same way. Before it, nothing in the
published directory knows the base, so the owner uploads the stub once,
made by `php bin/cron-stub.php ../../bakkit` with the path of the base
relative to the published directory (here from `~/public_html/bakkit` to
`~/bakkit`). Asking for the release that runs
again in `next` finishes its installation once more. A change of
`accounts` in `config.php` needs none of this: every cron run applies it
([ADR 0008](0008-accounts-keys-signed-messages-roles.md), section 1).

When the base itself lies below a directory the web server publishes, as
on hosts whose FTP root is reachable over HTTP, nothing in it may be
served. The installer writes a `.htaccess` with `Require all denied` into
the base. The owner uploads it before anything else, because the release
files arrive before the first installation.

`doctor --url` calls the address (check `web-cron`), so that a web server
that hands out the stub's source instead of running it is noticed.

### 5. The Flatpak

`packaging/flatpak/com.hawwwran.bakkit.yaml`: runtime and SDK
`org.freedesktop.Platform` 26.08 (Iced draws its own window; the portals
are D-Bus), command `bakkit-desktop`, with the command line `bakkit`,
the desktop entry, the icons, the tray icons and AppStream metadata.

Permissions, all of them:

| | Why |
|---|---|
| `--share=network` | the server |
| `--socket=wayland`, `--socket=fallback-x11`, `--share=ipc` | the window |
| `--device=dri` | drawing with the GPU; without it Iced draws in software |
| `--talk-name=org.kde.StatusNotifierWatcher` | the tray icon |

No file system access: folders come through the file chooser portal and
stay granted in the document portal (P03), keys are wrapped with the
Secret portal's per-app secret (ADR 0011), notifications and starting at
login go through their portals. Whether the document portal lets the
agent watch a granted folder recursively is gate G4; the agent rescans
where it cannot.

The build runs without network. Its sources are two local directories
that `scripts/build-flatpak` prepares, and pinned archives:

- the files git tracks that the build reads, as they are in the working
  tree;
- every crate of `Cargo.lock`, from `cargo vendor` (the build uses
  `--offline --locked`);
- the Rust toolchain of `rust-toolchain.toml`: the official `rustc`,
  `cargo` and `rust-std` archives with their SHA-256. The SDK's own Rust
  extension is a different version (1.98 today) and moves by itself; the
  package is built by the compiler the tests ran with. The toolchain stays
  in the build directory and is not part of `/app`.

The manifest pins the runtime and the SDK by commit (`runtime-commit`,
`sdk-commit`), not only by branch: a branch moves whenever Flathub
publishes, and the dependency rule (ADR 0002) wants a build that is 14
days old. The script installs those two commits into a Flatpak
installation of its own below `target/flatpak`, so the build neither
uses nor changes the user's or the system's installation, and runs the
manifest's steps with the host's `flatpak build` commands, the way
flatpak-builder does for a manifest of this shape (one module, local
directories and archives). flatpak-builder reads the same manifest; the
Flathub app of it floats as the runtime does, which is why the verifier
does not depend on it.

The build is exported to a local repository on the branch `stable` and
committed again as `beta`, both signed with `--gpg-sign`, and the summary
with them. Without a key given, the build signs with one it makes and
that the next build replaces (`target/flatpak/throwaway-key`), good for
nothing else; the release key is the owner's, kept off this repository, and its
public half goes into the `.flatpakrepo` file that users add. A Flathub
submission would list the crates as downloaded sources instead of a
vendored directory; that is later, and changes nothing in the program.

### 6. Upgrading the program

Flatpak keeps `~/.var/app/com.hawwwran.bakkit` across updates, the Secret
portal's secret belongs to the app ID, and the document portal's grants
too. What the program has to do itself is read the state an older version
wrote: the local state database carries a schema version in its
`user_version`, and the layout of the spool is part of it. A newer version
migrates forward in one transaction; an older version refuses a newer
state with a message and leaves it as it is, instead of guessing. A
database from the builds before versions were kept has version 0 and the
schema of version 1 (`fixtures/agent-state/m7.sql`). An update in the
middle of an upload is an interrupted upload (section 4) seen from the
other side.

### 7. Starting at login

The program asks to start at login (DESIGN.md, step 6 of setting up) and
has a switch for it in Settings. Inside the sandbox that is the Background
portal's request with autostart and `bakkit-desktop --background`; a
program installed outside the sandbox writes the XDG autostart entry
itself. A refusal changes nothing else: the program runs while it is open.

### 8. How it is checked

- The ZIP built twice is the same bytes, and holds what section 2 lists
  and nothing else. Built from a clone elsewhere, it is the same bytes
  again, and neither it nor the Flatpak's files name a directory of the
  computer that built them (M9). Built in the Debian container of
  `scripts/rebuild-in-container`, run by hand and not by the verifier, it
  was the same bytes as here for `ff2154d` on 2026-12-07.
- A stand-in for shared hosting (`dev/standin`): Apache 2.4 reading
  `.htaccess`, PHP-FPM behind FastCGI as the observed host runs it, and a
  cron panel that calls the cron address, every one of them as the
  unprivileged user that owns the home directory, in pinned images. The ZIP is unpacked into the home
  directory and installed by its `install.php` into a subdirectory of
  `public_html`. Against it the command line claims, backs up, restores,
  removes, recalls, closes and cancels, and `doctor --url` passes; no
  address reaches a stored object, the database, `config.php` or a dot
  file. This is the local half of P06; the real host is the owner's (gates
  G2, G10).
- The upgrade: the stand-in runs one release; a second, the same code with
  one more migration, is put beside it. While a backup is uploading, the
  second release's migration runs by itself, as an upgrade that stopped
  after it: the first release answers 503 and the backup stops. The
  second release's `install.php` finishes the upgrade; the backup run
  again completes; everything restores, and the versions from before,
  deadlines included, are unchanged. The state an older build of the
  program wrote is read by the new one (P05).
- Without a shell (section 4a): the release, the stub `bin/cron-stub.php`
  made and `next` are put into the stand-in as an upload does, and the
  stand-in's cron panel installs it through the cron address. An alias
  written into `config.php` is applied by asking for the running release
  again; a release with a file that differs from its `SHA256SUMS` is not
  installed; an upgrade to a release with one more migration keeps every
  version and restores equal. A claim reset and the list of accounts,
  each asked for by uploading `admin-request`, are carried out once, and
  the owner the reset shut out can no longer back up.
- The Flatpak is built without network into a repository signed with a
  throwaway key, on both branches. The verifier installs both branches from
  that repository into its own installation, compares the permissions with
  the manifest's and the files with what the package should hold, starts
  both programs in the sandbox, and has a repository signed with another
  key refused (P04). Installed and run in real sessions it is the owner's
  (P01 to P03).
- The verifier is made to fail: without a prerequisite, and with a
  required test that did not run (P07).

## Consequences

- Shared hosting without a shell can install from the cron panel and
  carry out the administrator's commands there; a host
  without `mod_rewrite` or `mod_headers` cannot serve Bakkit and is told
  so.
- Two releases side by side need twice the space of the code, which is
  small next to the storage.
- One more query per request, for the schema guard.
- The release signing key and where the repository is published are the
  owner's decisions, as are the real host and the real sessions.
