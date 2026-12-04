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
- a cron job every five minutes;
- a directory the web server does not publish, on a local filesystem (not
  NFS), for the code, the configuration, the database and the stored
  objects.

No database server: the database is one SQLite file (ADR 0015).

No root, no Composer, no Node and no shell of its own: the installer can
run once as a cron command.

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
  and the stubs `~/public_html/bakkit/index.php` and
  `~/bakkit/{cron,doctor,admin,migrate}.php`;
- runs the checks of `doctor`, through the web server too with `--url`,
  and prints the cron line.

It refuses a base, a release, a storage directory or a database inside the
published directory. Run again, it finishes what an interrupted run left undone. A
`WAIT cron` line on a new installation is expected until the cron job has
run once.

Who may have an account, how much may be stored and how long a removal can
be taken back are set in `config.php`; `config/config.example.php` of the
release explains every key. After a change to `accounts`, run
`php ~/bakkit/migrate.php`.

### Cron

```
*/5 * * * *  php /home/me/bakkit/cron.php
```

with the PHP the installer printed (`PHP_BINARY`). One run is bounded in
time; it reconciles uploads, carries out removals whose delay is over, and
records that it ran, which `doctor` checks.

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
| `private-code`, `private-storage` | the release or the storage lies inside the published directory, or the storage cannot be written | move them below the base and run `install.php` again |
| `database`, `schema` | no connection, no InnoDB, or a schema of another release | see the database settings; for the schema, see "Upgrading" |
| `server-identity`, `accounts` | `config.php` and the database do not belong together, or an account is missing from `accounts` | put the right `config.php` back, or the account's entry |
| `cron` | cron has not run for longer than it should | see that the cron job exists and run `cron.php` by hand to see its error |
| `removal` | removal has stopped, after a jump of the host's clock | check the host's date, then `php ~/bakkit/admin.php accept-clock --yes` |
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
- **`cron.php` says "cron run skipped: the database schema is not this
  release's".** The same: finish the upgrade.
- **A device says the server is full.** `storage.global_limit_bytes`, an
  account's `quota_bytes`, or the free space of the disk below
  `operational_reserve_bytes`. Versions waiting for removal still count
  until their delay is over; raising the limit is the only quick way.
- **Someone claimed an account by mistake, or lost the words and the
  device.** `php ~/bakkit/admin.php reset-claim HANDLE --yes` makes it
  claimable again; the old repository is removed after the protection
  delay and cannot be read without its words.
- **Backing the server up.** The database, `config.php` and `storage/`
  together, from the same moment; one without the others cannot be
  restored. The stored objects are encrypted: a copy of them reveals
  nothing without the recovery words. Copy the database the way SQLite
  makes a consistent copy while devices go on writing:

  ```bash
  php -r '(new PDO("sqlite:/home/me/bakkit/database/bakkit.sqlite", null, null, [Pdo\Sqlite::ATTR_OPEN_FLAGS => Pdo\Sqlite::OPEN_READWRITE]))->prepare("VACUUM INTO ?")->execute(["/home/me/bakkit-database.sqlite"]);'
  ```

  (or `sqlite3 bakkit.sqlite ".backup copy.sqlite"` where `sqlite3`
  exists). A plain copy of `database/` is torn unless nothing writes,
  and the API writes at any time, not only during cron.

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
