# Deploying Bakkit

How the server is put on a host, kept running and upgraded, and how the
desktop program is installed and updated. Why it is done this way is in
[ADR 0014](adr/0014-distribution-and-upgrades.md); the short version for
the hosting's cron panel is `INSTALL.txt` in the server ZIP.

## The server

### What the host needs

- PHP 8.5 with the Sodium and PDO SQLite extensions (both come with PHP),
  from the command line and behind the web server, running as the user
  that owns the files;
- a web server that reads `.htaccess` with `mod_rewrite` and `mod_headers`
  (Apache, LiteSpeed), or nginx configured as below;
- a cron job every 15 minutes or more often: a command, or a call of a
  URL;
- a directory the web server does not publish, on a local filesystem (not
  NFS), for the code, the configuration, the database and the stored
  objects.

No database server: the database is one SQLite file (ADR 0015).

No root, no Composer, no Node and no shell of its own: the installer can
run once as a cron command, or the cron address installs what was
uploaded (see "Without a shell").

### Installing

The ZIP holds one directory, `bakkit-server-<version>/`. It goes below a
private directory, the base, as it is:

```
~/bakkit/                        the base: never under the web server's root
    releases/bakkit-server-1.0.0/
~/public_html/bakkit/            where the page will be published
```

Then the installer of that release, from a shell or once from the cron
panel:

```bash
php ~/bakkit/releases/bakkit-server-1.0.0/bin/install.php \
    --base ~/bakkit --web-dir ~/public_html/bakkit --url https://example.org/bakkit/
```

Paths must be absolute (a shell expands `~`; a cron panel may not). The
installer:

- writes `~/bakkit/config.php`, mode 0600, with a new `server_id`, once:
  it never replaces an existing one;
- makes `~/bakkit/storage` and `~/bakkit/database`, mode 0700;
- copies the page and its `.htaccess` into the published directory, and
  refuses to overwrite a file there that it did not put there;
- creates the database `~/bakkit/database/bakkit.sqlite` and prepares it.
  It creates the file only while the storage holds no object: a database
  missing beside stored objects is a lost one, which it reports and does
  not replace;
- writes the file `~/bakkit/current`, which names the release that runs,
  and the stubs `~/public_html/bakkit/{index,cron}.php` and
  `~/bakkit/{cron,doctor,admin,migrate}.php`;
- runs the checks of `doctor`, through the web server too with `--url`,
  and prints the cron line.

It refuses a base, a release, a storage directory or a database inside the
published directory. Run again, it finishes what an interrupted run left undone. A
`WAIT cron` line on a new installation is expected until the cron job has
run once.

Who may have an account, how much may be stored and how long a removal can
be taken back are set in `config.php`; `config/config.example.php` of the
release explains every key.

A new installation has no storage limit; the server only stops taking
uploads when little of the disk is free. On shared hosting PHP may see the
free space of the whole machine: if your plan allows less, set
`storage.global_limit_bytes` to what it allows, or the plan's own limit
stops the database too.

To add an account, add an entry to `accounts`; to rename one, change its
`alias` and never its `handle`. The next cron run applies both
(`php ~/bakkit/migrate.php`, or a call of the cron address, applies them
now). The person then claims the account in the program. A new
`config.php` has no `accounts`, and the server one account, `owner` with
the empty alias: the first list must name it too,
`['handle' => 'owner', 'alias' => '']`, or it is blocked. To block an
account, take its entry out: from that moment it answers as if it did not
exist, nothing of it is removed, and its data still counts towards
`storage.global_limit_bytes`. Put the entry back with the same `handle`
and it goes on as before; a removal its owner asked for whose delay ended
meanwhile is then carried out at the next cron run. The list itself must
stay in `config.php` once it names anyone: without it the server takes
the file for damaged and serves nobody.

### Cron

Every 15 minutes or more often, either the command

```
*/15 * * * *  php /home/me/bakkit/cron.php
```

with the PHP the installer printed (`PHP_BINARY`), or, for a cron panel
that calls a URL, the cron address `https://example.org/bakkit/cron.php`.
One run is bounded in time; it reconciles uploads, carries out removals
whose delay is over, and records that it ran, which `doctor` checks: it
reports cron as stopped after an hour without a run.

The cron address takes no input and answers one word (`ran`, `upgraded`,
`skipped`, `failed`). It runs at most once a minute and one run at a
time, whoever calls it, so it needs no password; why a run failed goes to
the server's PHP log.

### Without a shell

A host with FTP and a cron panel that calls a URL, and nothing that runs
a command, is installed and upgraded by the cron address (ADR 0014,
section 4a). The owner uploads, in this order:

1. `.htaccess` with the line `Require all denied` into the base, when the
   base lies below a directory the web server publishes (some hosts
   publish the FTP root itself). It has to be there before the release.
2. The release, unpacked, into `releases/bakkit-server-<version>/` of the
   base.
3. Before the first installation only: the stub of the cron address as
   `cron.php` in the published directory. The release makes it, given the
   path of the base relative to the published directory, `../../bakkit`
   from `~/public_html/bakkit` to `~/bakkit`:
   `php bin/cron-stub.php ../../bakkit cron.php` (on any computer with
   PHP).
4. Last, the file `next` into the base, holding the release's directory
   name, `bakkit-server-<version>`.

Upload in binary mode: an FTP client that converts line endings changes
the files, and their `SHA256SUMS` then keeps the release from being
installed.

The next call of the cron address checks every file of the release
against its `SHA256SUMS`, installs it as `install.php` would, takes
`next` away and runs cron. Until then the release that ran before goes on
serving. A failed installation leaves `next`, answers `failed` and is
tried again at every call; cron does not run meanwhile. An installation by `install.php` from a shell takes away a
`next` that waits.

The commands of `admin.php` go the same way. Upload a file `admin-request`
into the base that holds one command as `admin.php` takes it, on one line:
`accounts`, `reset-claim HANDLE --yes` or `accept-clock --yes`. A call of
the cron address, within a minute or the panel's interval once the file
is ten seconds old (so that one still being uploaded is not taken), takes
the file away before it carries the command out, so the command runs once
even when the call is cut short. It appends what became of it to
`admin-result` in the base, below a line with the time and the request:
the command's output, or `refused:` or `failed:` with the reason. Download
`admin-result` to read it. A request that a call took and did not finish
is recorded as interrupted and not carried out again. A failed
installation holds requests back, as it holds cron.

### The web server

**Apache, LiteSpeed.** The `.htaccess` the installer copies does
everything: `api/` goes to `index.php` with the `Authorization` header, the
page gets its Content-Security-Policy and the other headers, `.wasm` its
type, and files beginning with a dot are refused. The directory needs
`AllowOverride All`, which shared hosting gives. Without `mod_rewrite` the API answers 404; without `mod_headers` the
page has no policy. `doctor --url` fails in both cases.

**nginx** does not read `.htaccess`. These rules, inside the `server` block
whose `root` holds the published directory, do the same; change `/bakkit/`
if the page is published elsewhere, and `fastcgi_pass` to the address of
PHP-FPM. The checks run exactly this block (`dev/standin/nginx.conf`).

<!-- nginx: begin -->
```nginx
location ^~ /bakkit/ {
    index index.html;
    # One object is at most 4 MiB and 1 KiB.
    client_max_body_size 5m;
    add_header X-Content-Type-Options nosniff always;
    add_header Referrer-Policy no-referrer always;
    add_header Content-Security-Policy "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'" always;

    # .htaccess, the installer's list of the page's files and the stub of
    # the front controller are not for downloading.
    location ~ ^/bakkit/(\.|index\.php$) {
        return 404;
    }

    location ^~ /bakkit/api/ {
        include fastcgi_params;
        fastcgi_param SCRIPT_FILENAME $document_root/bakkit/index.php;
        fastcgi_param SCRIPT_NAME /bakkit/index.php;
        fastcgi_pass php:9000;
    }

    # The cron address: run by PHP, never handed out as a file.
    location = /bakkit/cron.php {
        include fastcgi_params;
        fastcgi_param SCRIPT_FILENAME $document_root/bakkit/cron.php;
        fastcgi_param SCRIPT_NAME /bakkit/cron.php;
        fastcgi_pass php:9000;
    }
}
```
<!-- nginx: end -->

An nginx whose `mime.types` does not know `.wasm` serves it with another
type, and `doctor --url` says so (`web-wasm`); `application/wasm wasm;` in
its `types` block helps.

### Checking

```bash
php ~/bakkit/doctor.php --url https://example.org/bakkit/
```

Every line must say `PASS`. What a `FAIL` means:

| Check | Means | Do |
|---|---|---|
| `php-version`, `ed25519-verification` | the host's PHP is too old, or its Sodium does not verify signatures | Bakkit cannot run on it; ask the host or move |
| `request-body` | `post_max_size` is below one object | raise it in the hosting's PHP settings |
| `private-code`, `private-storage` | the release or the storage lies inside the published directory, the storage cannot be written, or its `staging/` and `objects/` are on two filesystems | move them below the base and run `install.php` again; keep `storage/` on one filesystem |
| `database`, `schema` | the database or its directory cannot be opened (or PHP lacks PDO SQLite), SQLite is older than 3.37, it keeps no write-ahead log, the file lies in the published directory, or the schema is of another release | the permissions of `database/`; an older SQLite: ask the host or move; no write-ahead log: put the base on a local disk, not NFS; published: move it below the base and run `install.php` again; for the schema, see "Upgrading" |
| `server-identity`, `accounts` | `config.php` and the database do not belong together, or `config.php` lost its `accounts` | put the right `config.php` back, or its `accounts` |
| `cron` | cron has not run for an hour | see that the cron job exists and run `cron.php` by hand, or call the cron address, to see its error |
| `web-cron` | the cron address is not run by PHP, or its run failed | the nginx rules under "The web server", or the PHP log |
| `removal` | removal has stopped, after a jump of the host's clock | check the host's date, then `php ~/bakkit/admin.php accept-clock --yes` (without a shell: `admin-request`) |
| `web-health` | the API is not reached at `--url` | `mod_rewrite`, `AllowOverride`, or the nginx rules |
| `web-page`, `web-wasm` | the page lacks its policy or headers, or `.wasm` has another type | `mod_headers`, or the nginx rules |
| `web-private` | a private file is served | the web server ignores `.htaccess`: fix its configuration before anything else |

### Upgrading

1. Back up the database (see "Backing the server up" below). Going back
   to an older release after its migrations is not offered.
2. Put the new release into `releases/` beside the old one.
3. Run its installer with the same `--base`, `--web-dir` and `--url`.

The installer copies the new page, migrates the database, points
`current` at the new release and runs the checks. Between the migration
and the switch, while the installer runs, the old release answers every
API request with 503 `SERVER_UPGRADING`: devices that are backing up wait and
go on by themselves, and no upload is lost (ADR 0014, section 4). No
deadline of a removal or a closure changes. The old release can be
removed once the new one passes `doctor`.

### When something is wrong

- **The API answers 503 `SERVER_UPGRADING` for longer than a minute.** An
  upgrade stopped after its migration. Run the installer of the newest
  release in `releases/` again.
- **`cron.php` says "cron run failed: the database schema is not this
  release's".** The same: finish the upgrade.
- **The cron address answers `failed` and `next` stays.** An installation
  the owner asked for cannot be done: a file of the release is missing or
  differs from its `SHA256SUMS` (upload it again), or a step failed. The
  PHP log of the host says which.
- **A new account is not found.** Cron has not run since its entry was
  added to `accounts`, or could not apply the list; its error output, or
  the PHP log for the cron address, says why ("accounts were not
  changed"). The alias of a blocked account cannot be given to another one.
- **A device says the server is full.** `storage.global_limit_bytes` or an
  account's `quota_bytes`, if you set one, or the free space of the disk below
  `operational_reserve_bytes`. Versions waiting for removal still count
  until their delay is over; raising the limit is the only quick way.
- **Someone claimed an account by mistake, or lost the words and the
  device.** `php ~/bakkit/admin.php reset-claim HANDLE --yes`, or the
  same as an `admin-request` without a shell, makes it claimable again;
  the old repository is removed after the protection delay and cannot be
  read without its words.
- **Backing the server up.** The database, `config.php` and `storage/`
  together, from the same moment; one without the others cannot be
  restored. The stored objects are encrypted: without the recovery words
  or a device's keys a copy shows no content and no names, though it does
  show sizes, times and how the objects relate
  ([threat model](threat-model.md), section 4). Copy the database the way
  SQLite makes a consistent copy while devices go on writing:

  ```bash
  php -r '(new PDO("sqlite:/home/me/bakkit/database/bakkit.sqlite", null, null, [Pdo\Sqlite::ATTR_OPEN_FLAGS => Pdo\Sqlite::OPEN_READWRITE]))->prepare("VACUUM INTO ?")->execute(["/home/me/bakkit-database.sqlite"]);'
  ```

  (or `sqlite3 bakkit.sqlite ".backup copy.sqlite"` where `sqlite3`
  exists). A plain copy of `database/` is torn unless nothing writes,
  and the API writes at any time, not only during cron.

### When an account is at risk

What the owner and the administrator can do when a key gets into the
wrong hands. Every step relies on the server doing what it is told; see the
last point for when the server itself is the problem. The commands read
the recovery words from standard input and run on any computer.

- **A device was stolen, or its keys copied.** `bakkit devices` lists the
  account's device keys with when each was enrolled and its versions in
  the history, which tells the stolen one from those at hand. Versions the
  server removed are not counted, so a device that backed up long ago may
  show none. `bakkit revoke-device URL KEY-ID` shuts the stolen one out at
  once, and the other devices back up on. What the device backed up
  stays, and so does what it can decrypt: everything backed up before and
  after is under the same key
  ([threat model](threat-model.md), section 3.5). With retention on, look
  at `bakkit events` for versions that left the history and `recall`
  them. The desktop window does not offer revocation yet.
- **It is not known which device.** `bakkit close-account` followed by
  `bakkit cancel-closure` revokes every device key and removes nothing.
  Each device that is kept is enrolled again with the words: in the window
  with "Recover access", on the command line with `bakkit enroll`.
- **The recovery words were stolen.** Whoever has them can do what the
  owner can, and the two can undo each other's steps; there is no lock
  that keeps the owner in and the thief out. Watch the events, and recall
  and cancel within the delay. The way out is to export everything (the
  recovery page or `bakkit restore`), have the administrator run
  `reset-claim` and claim the account again with new words. The old
  repository is removed after the delay and cannot be brought back.
- **The administrator's part.** `reset-claim` is the only administrative
  step on an account: it ends every key and session and retires the
  repository. There is no administrative lock that keeps an account
  readable and frozen; the owner's closure comes closest. On a host
  without a shell it is uploaded as an `admin-request` (see "Without a
  shell").
- **The server itself is compromised.** Someone who controls the host's
  files, database or PHP can skip the delays, remove data or serve an
  older state, and none of the steps above holds against them. Content
  and names stay encrypted. What helps is an export or a copy of the
  files kept elsewhere, and recovering with the desktop program rather
  than the page ([threat model](threat-model.md), sections 3.3 and 3.4).

## The desktop program

Bakkit for the desktop is a Flatpak, `com.hawwwran.bakkit`, from a signed
repository with the branches `stable` and `beta`
([packaging/flatpak/README.md](../packaging/flatpak/README.md)). Flatpak
updates it: `flatpak update`, or the software centre when it is set to
update by itself, which is the user's choice. Bakkit never downloads code
and never writes into `/app`; its keys, folders, history and queue stay in
`~/.var/app/com.hawwwran.bakkit` across updates, and a newer version reads
what an older one wrote (ADR 0014, section 6). An older version refuses a
state that a newer one wrote, and changes nothing in it.

Outside Flatpak, `packaging/linux/install-user` puts a build into
`~/.local` for one user.

Bakkit asks once, after the first folders are chosen, whether it may start
at login, and has a switch for it in Settings. In the sandbox the desktop
asks through the Background portal; outside it Bakkit writes
`~/.config/autostart/com.hawwwran.bakkit.desktop`. Without it, Bakkit backs
up while it runs.
