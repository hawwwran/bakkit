# Progress log

Short and current: what is done, how it was verified, what blocks, what is
next. Details per milestone are in `docs/evidence/`.

## Status on 2026-12-03

| Milestone | State |
|---|---|
| M0 Contract and integration spikes | Automated checks pass (21/21). Not complete: 6 real-environment checks pending |
| M1 Format and crypto | Automated checks pass (28/28, the 21 of M0 included). C10 and the server halves of C07, C08, C09 and C12 are carried to M2, M3 and M5 |
| M2 Accounts and authorization | Automated checks pass (32/32, the 28 of M0 and M1 included). The parts of A10 and A14 that need export are carried to M7 |
| M3 Transactional backup and restore | Automated checks pass (37/37, the 32 of M0 to M2 included). Q08, Q10 and Q12 are finished in M4 |
| M4 History and protected deletion | Automated checks pass (41/41, the 37 of M0 to M3 included). Automatic pruning is implemented and off until gate G1 is settled. The browser halves of D11 and A14 are carried to M7, the agent's half of D16 to M5 |
| M5 Background agent | Automated checks pass (45/45, the 41 of M0 to M4 included). The check with the real keyring (M5-KEYRING) is the owner's. Choosing folders, notifications and restore in a window are M6 |
| M6 Desktop UX | Next |
| M7 to M9 | Not started |

## Plan and where it stands

The milestones of plan section 15, each with the slices it is built in. A
box is ticked when the slice is in the repository with its tests passing; a
milestone is ticked when `scripts/verify --milestone Mx --automated-only`
passes on the committed tree. "owner" marks what only the owner can do.

- [x] **M0 Contract and integration spikes** (automated part)
  - [ ] owner: six real-environment checks, see "M0" below
- [x] **M1 Format and crypto**
- [x] **M2 Accounts and authorization**
- [x] **M3 Transactional backup and restore**
- [x] **M4 History and protected deletion**
  - [x] server: retention policy, version states, collector, leases, closure, quarantine, clock guard, events, footprint
  - [x] client: operations, status, events, leases in restore, command line
  - [x] ADR 0010, API description, traceability, evidence
  - [x] three review rounds and their fixes
  - [x] verifier passes on the final tree; committed
  - [ ] owner: gate G1 (retention windows), then switch retention on
- [x] **M5 Background agent** (F01 to F10, C10) (automated part)
  - [x] ADR 0011: roots, local state, queue, spool, keyring, single instance
  - [x] several roots with stable IDs; overlapping roots refused (F01)
  - [x] local state database: what was backed up, so unchanged files are not read again
  - [x] scanner rules: unavailable root is not a deletion (F04), symlinks (F05), own files excluded (F08), file changing while read (F09)
  - [x] watcher with rescan on overflow (F02, F03)
  - [x] durable queue and bounded encrypted spool; offline, restart and sleep (F06)
  - [x] device setup and enrollment; keys in a vault under the keyring's secret; locked keyring means LOCKED (C10)
  - [x] agent process: single instance, runs without the GUI, clean quit (F07)
  - [x] restore path safety (F10); archive paths belong to the browser export of M7
  - [x] closure stops writes; removed versions are backed up again; quota blocks without removing anything
  - [x] `bakkit-desktop --background` and `--setup`, `bakkit agent` commands
  - [x] verifier steps, evidence, review, commit
  - [ ] owner: M5-KEYRING, the agent with the real keyring (docs/evidence/M5.md)
- [ ] **M6 Desktop UX** (B01 to B03, P02, P03)
  - [ ] ADR 0012: the window and the agent in one process; what needs the recovery words; tray, notifications, close and quit
  - [x] agent as a service: own thread, status and progress readable while a round runs, pause and quit take effect inside a round
  - [ ] design tokens (light, dark), typography, spacing; navigation shell with the footer and the issue banner; 820x600
  - [ ] strings in one place, English and Czech
  - [ ] onboarding: server and alias, create with the words shown and confirmed, recover access, first folders
  - [ ] Overview: status card, capacity, folders, recent activity, banners for pending deletion and closure
  - [ ] Folders: add through the file chooser, remove, unavailable, confirm empty
  - [ ] Restore: browse the tree and the versions, restore to a new place; deleted files through a filter
  - [ ] Pending deletion: list with deadlines, recall and release with the recovery words
  - [ ] Activity: issues with problems/all, action per issue
  - [ ] Settings: connection, backup, history and protection (read-only policy), security, appearance, about
  - [ ] tray icon with states, menu, notifications; closing the window keeps the agent, Quit ends it, second start shows the window (F07)
  - [ ] icon exports and the symbolic tray icon (B01 to B03)
  - [ ] screenshots of every state from a headless render, light and dark, 100 and 200 percent; keyboard walk
  - [ ] verifier steps, evidence, review, commit
  - [ ] owner: real-session checks on GNOME, Cinnamon and KDE (P02, P03, B03), screen reader (G9)
- [ ] **M7 Browser recovery and account exit** (W01 to W12)
- [ ] **M8 Distribution and actual hosting** (P01 to P07)
- [ ] **M9 Release candidate**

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
5. `M0-GATE-RETENTION`: fixed buckets or rolling window. The fixed-window policy is built and tested (M4) and stays off until this is settled.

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

## M3

Verified with:

```
scripts/verify --milestone M3 --automated-only   # 37 passed, 0 failed, 0 skipped, exit 0
```

Run `20261203T183543Z`. Inside it: PHPUnit 204 tests, the four live tests of
`crates/agent/tests/storage_flows.rs`, the server dump check, the command
line walk and the storage accounting check.

Evidence, limits found and what is carried forward: [docs/evidence/M3.md](docs/evidence/M3.md).
Design: [ADR 0009](docs/adr/0009-uploads-commits-storage-quota.md).

Decisions taken without asking, all reversible before real backups exist:

- Uploads, commits, accounting and the reconciler as in ADR 0009.
- A lost object is answered `410 OBJECT_LOST` and replaced by the next
  upload of its ID; a version with a lost manifest is listed as unreadable
  and stops nothing else.
- `bakkit backup` records no deletion for a root that lists as empty while
  its last backup had files, unless it is run with `--empty-is-deleted`.
- `bakkit claim` prints the recovery words before it sends the claim.
- The command line keeps the device key in a file of mode 0600 in the state
  directory; the keyring comes with the desktop application.

Open for the owner (none of it blocks M4):

- Format v1 has no root name and records no empty directories; a restore
  names each root's directory by its ID.
- A file name that is not UTF-8 is skipped and `bakkit backup` exits with an
  error (the question from M1).
- A file whose latest version is unreadable is named by every later restore
  until its owner asks for the removal of that version (`bakkit remove-version`).

## M4

Verified with:

```
scripts/verify --milestone M4 --automated-only   # 41 passed, 0 failed, 0 skipped, exit 0
```

Run `20261203T211949Z`. Inside it: PHPUnit 268 tests, the seven live tests of
`crates/agent/tests/storage_flows.rs`, the command line walk through
removal, recall, release, closure and cancellation, and a check that the
server of the run removed nothing before a deadline.

Evidence, limits found and what is carried forward: [docs/evidence/M4.md](docs/evidence/M4.md).
Design: [ADR 0010](docs/adr/0010-history-and-protected-deletion.md).

Decisions taken without asking, all reversible before real backups exist:

- Retention, version states, collection, leases, closure, quarantine and the
  clock guard as in ADR 0010.
- Automatic pruning is off by default until gate G1 is settled. A server of
  this state removes a version only when its owner asked and the delay is
  over.
- Removing one version is a signed operation that starts the delay; while a
  closure is pending, operations on single versions are refused.
- A closed account stays unclaimable until the administrator resets its
  claim. A reset cannot be undone; the old repository is kept for the delay.
- A clock step of more than 24 hours between two cron runs stops removal
  until `php bin/admin.php accept-clock --yes`. A host that was down for
  more than a day stops the same way.

## M5

Verified with:

```
scripts/verify --milestone M5 --automated-only   # 45 passed, 0 failed, 0 skipped, exit 0
```

Evidence: [docs/evidence/M5.md](docs/evidence/M5.md). Design:
[ADR 0011](docs/adr/0011-background-agent.md).

What exists: the background agent as a library (`bakkit_agent::agent`) and
as a process (`bakkit-desktop --background`), set up with `bakkit-desktop
--setup` and driven with `bakkit agent`. It watches several folders, backs
up what changed, keeps what it did in a local database, captures changes
into a bounded encrypted spool while the server is away, and reports one
state and a list of issues.

Decisions made on the way (all in ADR 0011):

- The device keeps its signing key and the two data keys in a vault that
  only the keyring's secret opens. It does not keep the recovery words, the
  read key or the management key, so a stolen state directory cannot close
  the account or ask for a removal. No keyring means nothing is set up.
- A root that is missing, empty or unreadable records no deletion until the
  user confirms it. A deletion needs the path to be missing for 30 seconds.
- inotify directly, one watch per directory; the hourly rescan is what makes
  the backup complete. The `notify` crate's current release was younger
  than 14 days.
- A full quota stops every upload; nothing is removed to make room.
- A device set up for an account that has backups starts new roots. It does
  not adopt another device's.

Found by its own tests while it was built: a queued path below a folder
that had been replaced by a link was read through the link. Fixed, with a
test that fails without the fix (F05).

Open for the owner (none of it blocks M6):

- M5-KEYRING: run the agent once with the real keyring, as
  docs/evidence/M5.md describes. Not done at night on purpose: it would
  have put a keyring prompt on the running session.
- Gate G1: confirm the fixed 24-hour windows or ask for a rolling one.
- Plan section 4.2 wants a way back for the old owner of a reset account
  during the quarantine, or an administrator's undo. Neither exists.
- A file system mounted below a selected folder that goes away is seen as
  its files being deleted (ADR 0011, section 11). Detecting it means
  remembering the device number of every directory; say if version 1
  should have it.

## Next step

M6, the desktop application (B01 to B03, P02, P03): the window on top of
the agent that M5 runs, with setup, folder selection, the state and the
issues, pending deletions with recall, restore, and the tray or its
fallback. Gates G4 (portals) and G9 (accessibility) touch it.

## Resuming

- Long-running dev stack: `docker compose -f dev/compose.yaml up -d --build`,
  then `docker compose -f dev/compose.yaml exec php php /srv/bakkit/server/bin/migrate.php`.
  It listens on http://127.0.0.1:18480 and has unclaimed test accounts
  (`dev/config.dev.php`); the client tests in
  `crates/agent/tests/account_flows.rs` claim them, so they run once per
  fresh database (`scripts/verify` starts its own). Stop with `docker compose -f dev/compose.yaml down`
  (add `-v` to drop its data).
- Nothing is pushed anywhere; the repository has no remote.
