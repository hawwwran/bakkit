# Progress log

Short and current: what is done, how it was verified, what blocks, what is
next. Details per milestone are in `docs/evidence/`.

## Status on 2026-12-03

| Milestone | State |
|---|---|
| M0 Contract and integration spikes | Automated checks pass (21/21). Not complete: 6 real-environment checks pending |
| M1 Format and crypto | Automated checks pass (28/28, the 21 of M0 included). C10 and the server halves of C07, C08, C09 and C12 are carried to M2, M3 and M5 |
| M2 Accounts and authorization | Automated checks pass (32/32, the 28 of M0 and M1 included). The parts of A05, A06, A10, A12 and A14 that need object, recall or export routes are carried to M3, M4 and M7 |
| M3 Transactional backup and restore | Next |
| M4 to M9 | Not started |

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

## M2

Verified with:

```
scripts/verify --milestone M2 --automated-only   # 32 passed, 0 failed, 0 skipped, exit 0
```

Evidence and what is carried forward: [docs/evidence/M2.md](docs/evidence/M2.md).

Decisions taken without asking, all reversible before real accounts exist:

- Accounts, key roles and signed messages as in ADR 0008 (gate G6).
- Scheduling closure revokes every device key; cancelling re-enables none.
- GET and POST only; management operations have no session.
- `ed25519-dalek` 3.0.0 with `curve25519-dalek` held at 5.0.0, because 5.1.0
  was four days old.

## Next step

M3: transactional backup and restore. The CLI backs up through the PHP
server into SQL and storage and a clean client restores from it: plan,
reserve, object upload, commit and abort with quota accounting, immutable
objects and the reconciler; catalog, version and object reads. Acceptance
tests Q01 to Q12 and C08, and the server halves of C07 and C12.

## Resuming

- Long-running dev stack: `docker compose -f dev/compose.yaml up -d --build`,
  then `docker compose -f dev/compose.yaml exec php php /srv/bakkit/server/bin/migrate.php`.
  It listens on http://127.0.0.1:18480 and has five unclaimed test accounts
  (`dev/config.dev.php`); the client tests in
  `crates/agent/tests/account_flows.rs` claim them, so they run once per
  fresh database (`scripts/verify` starts its own). Stop with `docker compose -f dev/compose.yaml down`
  (add `-v` to drop its data).
- Nothing is pushed anywhere; the repository has no remote.
