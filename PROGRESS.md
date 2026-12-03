# Progress log

Short and current: what is done, how it was verified, what blocks, what is
next. Details per milestone are in `docs/evidence/`.

## Status on 2026-12-03

| Milestone | State |
|---|---|
| M0 Contract and integration spikes | Automated checks pass (21/21). Not complete: 6 real-environment checks pending |
| M1 Format and crypto | Automated checks pass (28/28, the 21 of M0 included). C10 and the server halves of C07, C08, C09 and C12 are carried to M2, M3 and M5 |
| M2 Accounts and authorization | Next |
| M3 to M9 | Not started |

## M0

Verified with:

```
scripts/verify --milestone M0 --automated-only   # 21 passed, 0 failed, 0 skipped, exit 0
scripts/verify --milestone M0                    # exit 1: manual checks pending
```

Evidence and the full list of checks: [docs/evidence/M0.md](docs/evidence/M0.md).

Blocked on the owner or on other machines (none of it blocks M1 to M3):

1. `M0-HOST-PROBE`: run `server/tools/hosting-probe.php` on the real host.
2. `M0-PORTAL-GNOME`: run the portal spike in this desktop session
   (`packaging/flatpak/README.md`); it writes to the login keyring, so it was
   left for the owner.
3. `M0-PORTAL-CINNAMON`, `M0-PORTAL-KDE`: the same on those desktops.
4. `M0-SCREEN-READER`: Iced skeleton with Orca.
5. `M0-GATE-RETENTION`: fixed buckets or rolling window (blocks pruning in M4 only).

Decisions taken without asking, all reversible:

- Rust 1.100.0, PHP 8.5.12 image, MariaDB 10.11.18, nginx 1.30.6: the newest
  releases at least 14 days old on 2026-12-03 (ADR 0002).
- `pin-project-lite` held at yanked 0.2.17 instead of the one-day-old 0.2.19;
  review due 2026-12-16 (ADR 0002).
- No runtime Composer dependencies on the server; configuration and
  migrations are PHP files (ADR 0003).
- Application ID `com.hawwwran.bakkit` (ADR 0004).
- Blocking HTTP client; redirects are never followed (ADR 0006).
- Format v1 design: one AES-256-GCM key per object ID, nonce derived from the
  encrypted input, raw DEFLATE, FastCDC (ADR 0007).

## M1

Verified with:

```
scripts/verify --milestone M1 --automated-only   # 28 passed, 0 failed, 0 skipped, exit 0
```

Evidence, measurements and what is carried forward:
[docs/evidence/M1.md](docs/evidence/M1.md).

Decisions taken without asking, all reversible before real data exists:

- Format v1 as in ADR 0007, with the manifest rules added to its section 7
  during implementation.
- A second implementation of the format in PHP (`fixtures/format-v1/reference.php`)
  as the source of known-answer vectors.
- Restore to disk never overwrites and refuses paths through symlinks.

Open question for the owner, not blocking: file names that are not valid
UTF-8 cannot be stored in a format v1 manifest. Options are to skip and
report them (current intent) or to change the path field to raw bytes before
any real backup exists.

## Next step

M2: accounts and authorization. Start with the ADR for gate G6 (canonical
signed messages, roles, credential delegation), then the server tables and
endpoints for claim, challenge and envelope retrieval, the Rust client for
them, and acceptance tests A01 to A14.

## Resuming

- Long-running dev stack: `docker compose -f dev/compose.yaml up -d --build`,
  then `docker compose -f dev/compose.yaml exec php php /srv/bakkit/server/bin/migrate.php`.
  It listens on http://127.0.0.1:18480. Stop with `docker compose -f dev/compose.yaml down`
  (add `-v` to drop its data).
- Nothing is pushed anywhere; the repository has no remote.
