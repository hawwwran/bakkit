# Progress log

Short and current: what is done, how it was verified, what blocks, what is
next. Details per milestone are in `docs/evidence/`.

## Status on 2026-12-03

| Milestone | State |
|---|---|
| M0 Contract and integration spikes | Automated checks pass (21/21). Not complete: 6 real-environment checks pending |
| M1 Format and crypto | In progress |
| M2 to M9 | Not started |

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

## Next step

M1: implement ADR 0007 in `bakkit-core` (canonical encoding, recovery phrase,
envelope, object encryption, chunking, manifests, restore), with acceptance
tests C01 to C06, C09, C11 and C12 at core level, published vectors, the same
tests on wasm32, property tests of the parsers, and measured Argon2id cost
native and in the browser. C07, C08 and C10 need the server path and the
agent and stay with M3 and M5.

## Resuming

- Long-running dev stack: `docker compose -f dev/compose.yaml up -d --build`,
  then `docker compose -f dev/compose.yaml exec php php /srv/bakkit/server/bin/migrate.php`.
  It listens on http://127.0.0.1:18480. Stop with `docker compose -f dev/compose.yaml down`
  (add `-v` to drop its data).
- Nothing is pushed anywhere; the repository has no remote.
