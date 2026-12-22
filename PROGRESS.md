# Progress log

Short and current: what is done, how it was verified, what blocks, what is
next. Details per milestone are in `docs/evidence/`.

## Status on 2026-12-07

| Milestone | State |
|---|---|
| M0 Contract and integration spikes | Automated checks pass (21/21). Not complete: 5 real-environment checks pending |
| M1 Format and crypto | Automated checks pass (28/28, the 21 of M0 included). C10 and the server halves of C07, C08, C09 and C12 are carried to M2, M3 and M5 |
| M2 Accounts and authorization | Automated checks pass (32/32, the 28 of M0 and M1 included). The parts of A10 and A14 that need export are carried to M7 |
| M3 Transactional backup and restore | Automated checks pass (37/37, the 32 of M0 to M2 included). Q08, Q10 and Q12 are finished in M4 |
| M4 History and protected deletion | Automated checks pass (41/41, the 37 of M0 to M3 included). Automatic pruning is implemented and off until gate G1 is settled. The browser halves of D11 and A14 are carried to M7, the agent's half of D16 to M5 |
| M5 Background agent | Automated checks pass (45/45, the 41 of M0 to M4 included). The check with the real keyring (M5-KEYRING) is the owner's. Choosing folders, notifications and restore in a window are M6 |
| M6 Desktop UX | Automated checks pass (53, the 45 of M0 to M5 included). Five checks in real sessions are the owner's: GNOME, Cinnamon, KDE, the portal's folder grant, a screen reader. Screen-reader access is not there (gate G9) |
| M7 Browser recovery and account exit | Automated checks pass (65, the 53 of M0 to M6 included). The recovery page in Firefox and on a phone is the owner's check (M7-OTHER-BROWSERS) |
| M8 Distribution and actual hosting | Automated checks pass (73, the 65 of M0 to M7 included). The real host and the Flatpak in real sessions are the owner's (three M8 checks); the release key and the homepage were settled on 2026-12-07 |
| M9 Release candidate | Automated checks pass (83, the 74 of M0 to M8 included). The 24-hour soak passed, judged by the owner on 2026-12-08 (M9-SOAK); the threat model's open questions are the owner's |

## Plan and where it stands

The milestones of plan section 15, each with the slices it is built in. A
box is ticked when the slice is in the repository with its tests passing; a
milestone is ticked when `scripts/verify --milestone Mx --automated-only`
passes on the committed tree. "owner" marks what only the owner can do.

- [x] **M0 Contract and integration spikes** (automated part)
  - [ ] owner: five real-environment checks, see "M0" below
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
- [x] **M6 Desktop UX** (B01 to B03, P02, P03; automated part)
  - [x] ADR 0012: the window and the agent in one process; what needs the recovery words; keyboard; tray, notifications, close and quit
  - [x] agent as a service: own thread, status and progress readable while a round runs, pause and quit take effect inside a round
  - [x] design tokens (light, dark), typography, spacing; navigation shell with the footer and the issue banner; 820x600
  - [x] strings in one place, English and Czech
  - [x] onboarding: server and alias, create with the words shown and confirmed, recover access, first folders
  - [x] Overview: status card, capacity, folders, recent activity, banners for pending deletion and closure
  - [x] Folders: add through the file chooser, remove, unavailable, confirm empty
  - [x] Restore: browse the tree and the versions, restore to a new place; deleted files through a filter
  - [x] Pending deletion: list with deadlines, recall and release with the recovery words
  - [x] Activity: issues with problems/all, action per issue
  - [x] Settings: connection, backup, history and protection (read-only policy), security, appearance, about
  - [x] account closure and its cancellation from the window; reading with the words while a closure is pending
  - [x] keyboard: every control a stop for Tab, focus ring, dialogs keep the focus, Escape cancels
  - [x] tray icon with states, menu, notifications; closing the window keeps the agent, Quit ends it, second start shows the window (F07)
  - [x] icon exports and the symbolic tray icons (B01, B02, the automated part of B03); desktop entry
  - [x] screenshots of every state from a headless render, light and dark, 100 and 200 percent; keyboard walk
  - [x] the whole flow against the live server without a terminal; the built program on a virtual display and on a bus of its own
  - [x] verifier steps, evidence, review, commit
  - [ ] owner: real-session checks on GNOME, Cinnamon and KDE (P02, B03), the portal's folder grant (P03), screen reader (G9): docs/evidence/M6.md
  - [ ] not in the agent yet, so not in the window: exclusions, bandwidth cap, start at login (M8 brings the last with the package)
- [x] **M7 Browser recovery and account exit** (W01 to W12)
  - [x] the client of the server's API in a crate of its own (`bakkit-client`), out of the agent, with the transport chosen by the target: the browser has to run the same catalog, session, lease and recovery code
  - [x] ADR 0013: the browser application (worker and WASM, synchronous requests in the worker, keys in memory only, export methods, CSP)
  - [x] ZIP64 writer without compression, incremental, checked against `unzip` and Python's `zipfile`
  - [x] export engine: selection (current files, whole account, all recoverable history), safe and disambiguated paths, index, leases, step by step so it can be cancelled; the same code natively and in the browser
  - [x] WASM bindings: unlock from URL, alias and words; catalog as data; one version; export steps; lifecycle and its management actions; lock
  - [x] page: unlock, Files, History, Pending deletion, Exports, Account, Lock; names escaped, nothing of a file executed; inactivity lock
  - [x] saving: a stream to a file where the browser can, bounded independent archives with an index and a checklist where it cannot
  - [x] browser driver for the checks (DevTools protocol, no package) and W01, W04 to W12 against the real PHP server
  - [x] W02: the permission matrix of the read and the management session against every route
  - [x] W03: 5 GiB export, hashes against the native restore, memory under the budget
  - [x] verifier steps, evidence, review, commit
  - [x] preview of text and raster images; selecting whole folders; the licence in the footer
  - [ ] owner: M7-OTHER-BROWSERS, the page in Firefox and on a phone (docs/evidence/M7.md)
- [x] **M8 Distribution and actual hosting** (P01 to P07) (automated part)
  - [x] ADR 0014: how the server and the desktop program are delivered, updated and upgraded
  - [x] schema guard: a request is served only by code that expects the database's schema (503 `SERVER_UPGRADING`)
  - [x] production ZIP: the server and the built page, nothing for npm, Composer or root to do on the host; `scripts/build-server-zip`, reproducible
  - [x] installation on a host: configuration with generated IDs, `doctor` that checks Sodium by verifying a signature, the PDO driver, storage outside the web root, cron; subdirectory deployment
  - [x] the ZIP on a stand-in for shared hosting (Apache with PHP, no root, a subdirectory, cron by command; nginx with the rules of the guide): claim, backup, restore, recall, closure; direct fetch of storage denied (the local half of P06)
  - [x] Flatpak of the application: manifest with every dependency inside, no network at build time, least permissions, built into a local repository signed with a test key; stable and beta branches (P04)
  - [x] the program's local state carries a schema version; a newer state is refused, an older one migrated forward
  - [x] upgrade: state and schema of an older version read by the new one, an upgrade interrupted during an upload retried safely, deadlines unchanged (P05)
  - [x] start at login: asked for while setting up, a switch in Settings; the Background portal in the sandbox, the XDG autostart entry outside it
  - [x] the verifier fails on a missing prerequisite and on a skipped required test (P07), tested as such
  - [x] deployment, upgrade and runbook documentation (`docs/deploy.md`)
  - [x] verifier steps, evidence, review, commit
  - [ ] owner: the ZIP on the real host (M8-REAL-HOST: P06; gates G2 and G10 settled on 2026-12-04), the Flatpak in real sessions (M8-FLATPAK-SESSION, M8-FLATPAK-DESKTOPS: P01, P02, P03); the homepage (M8-RELEASE-KEY) settled on 2026-12-07
- [x] **M9 Release candidate** (automated part)
  - [x] requirement and test matrix complete: every MUST has its status, the checks of M9 are in `docs/traceability.md`
  - [x] SBOM, THIRD_PARTY_NOTICES, source links (gate G11 settled on 2026-12-07)
  - [x] threat model (`docs/threat-model.md`), checked against the ADRs and the code; its open questions are the owner's
  - [x] drills: empty-device and browser-only recovery, corruption, recall, a closure scheduled and taken back, revocation (`scripts/browser-flows drills`); a closure carried through to the purge is M4's, on the server's clock
  - [x] concurrency stress (`scripts/stress`): three accounts, each from two folders at once, while read, restored and changed
  - [x] the 24-hour soak, from 2026-12-07 to 2026-12-08 (`target/soak/2026-12-07`), judged passed by the owner (M9-SOAK)
  - [x] verifier steps, evidence, review, commit
  - [ ] owner: the threat model's open questions

## M0

Verified with:

```
scripts/verify --milestone M0 --automated-only   # 21 passed, 0 failed, 0 skipped, exit 0
scripts/verify --milestone M0                    # exit 1: manual checks pending
```

Evidence and the full list of checks: [docs/evidence/M0.md](docs/evidence/M0.md).

Blocked on the owner or on other machines (none of it blocks M1 to M3).
`M0-HOST-PROBE` passed on the owner's host on 2026-12-04.

1. `M0-PORTAL-GNOME`: run the portal spike in this desktop session
   (`packaging/flatpak/README.md`); it writes to the login keyring, so it was
   left for the owner.
2. `M0-PORTAL-CINNAMON`, `M0-PORTAL-KDE`: the same on those desktops.
3. `M0-SCREEN-READER`: Iced skeleton with Orca.
4. `M0-GATE-RETENTION`: fixed buckets or rolling window. The fixed-window policy is built and tested (M4) and stays off until this is settled.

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

## M6

Verified with:

```
scripts/verify --milestone M6 --automated-only   # 53 passed, 0 failed, 0 skipped, exit 0
```

Evidence, the checks, the screenshots and the steps for the owner's
checks: [docs/evidence/M6.md](docs/evidence/M6.md). Design:
[ADR 0012](docs/adr/0012-desktop-window.md).

What works: `bakkit-desktop` opens a window in which a device is set up
(a free account with its recovery words shown and asked back, or an
account that has backups with the words typed), folders are chosen, the
state and every problem are shown with the one action that deals with
them, files and older versions are restored without overwriting anything,
versions are removed, recalled and released, the account is closed and
the closure cancelled. The agent runs in the same process: closing the
window leaves it backing up, Quit ends it, a second start shows the
window. Outside the window there is a tray item with an icon per state
and a menu, and notifications for what needs the owner.

Run `20261204T011647Z`, after three rounds of `/code-review medium` whose
findings are listed in the evidence ("Found while it was built").

How it was verified without the owner's desktop: every state drawn
without a display in three sizes, dark and Czech, with its words and its
main action checked; the window's rules as plain functions; the whole
flow pressed through against the real PHP server; the tray item and the
notifications on a bus of the test's own with a stand-in host and portal;
the built program on a virtual display with real key presses.

Decisions taken without asking, all reversible:

- The window's own controls for the keyboard, because Iced's buttons take
  no focus. No screen reader: Iced 0.14 has no accessibility tree. This
  is gate G9 and the owner's call.
- Management operations ask for the recovery words each time and forget
  them; a pending closure makes reading ask for them too, once per run.
- Versions waiting to be removed are one notification and do not change
  the tray's icon; a closure, lost access, a full quota, damage and a
  failure are told with high priority.
- Quit in the tray's menu quits without asking.
- `packaging/linux/install-user` installs for one user below `~/.local`
  for the session checks. The Flatpak is M8.

Open for the owner (none of it blocks M7):

- The five `M6-*` checks, and with them a look at the window itself:
  wording, layout and the tray icons are a first version made to the
  letter of DESIGN.md, not yet seen by the person who has to like them.
- Gate G9: version 1 without a screen reader, or a GTK4 window.
- What was told by a notification is remembered for one run of the
  program: something that still holds at the next start is told again.
- M5-KEYRING, gate G1 and the M0 checks, as before.

## M7

Verified with:

```
scripts/verify --milestone M7 --automated-only   # 65 passed, 0 failed, 0 skipped, exit 0
```

Evidence, the checks, the 5 GiB measurement, screenshots and the steps for
the owner's check: [docs/evidence/M7.md](docs/evidence/M7.md). Design:
[ADR 0013](docs/adr/0013-browser-recovery.md).

What works: the server's own page restores without a device or an
installed program. The account name and the recovery words unlock it; the
keys stay in a worker's memory until Lock or 15 minutes without input.
Files, History and Pending deletion show what the account holds; a file
is previewed, downloaded, or exported with others as ZIP archives that
other tools read: straight into one file where the browser can write into
a file, as independent archives of at most 256 MiB with an index and a
checklist everywhere else. Every file is verified while it is decrypted,
and an export that could not read something names it and is never called
complete. Recalling and keeping a version, closing the account and
cancelling the closure take the words again; an export closes nothing.

Run `20261204T063925Z`, after three rounds of `/code-review medium`.

How it was verified: headless Chrome driven over the DevTools protocol
with the mouse and the keyboard against the real PHP server, accounts made
by the command line client, every archive read back by `unzip` and
Python's `zipfile` and every file's hash compared with the file that was
backed up. 5 GiB written straight into a file took 129 MiB above the
browser's baseline (budget 256 MiB) and equals the native restore file by
file.

Decisions taken without asking, all reversible:

- The client of the server's API moved out of the agent into
  `bakkit-client`, so that the browser runs the same catalog, session,
  lease, recovery and export code. In the browser it asks the server
  synchronously inside a worker.
- A root is called `folder-<8 hex digits>` in the page and in archives:
  the server knows no name for it.
- Archives are stored, not compressed, and always ZIP64.
- 256 MiB per archive where the browser cannot write into a file; a
  larger file gets an archive of its own.
- Previews: text as text, PNG, JPEG, GIF and WebP as pictures, at most
  8 MiB; SVG and HTML are text.
- Revoking a device is not in the page (the desktop window has it).

Open for the owner (none of it blocks M8):

- M7-OTHER-BROWSERS: Firefox now; a phone when a server is reachable
  under HTTPS (M8).
- Gate G7: confirm 256 MiB as the streaming budget and as the size of a
  bounded archive.
- Gate G11: settled on 2026-12-07 with the public repository; About
  shows it and the page's footer links it.
- The page's wording and layout, in English and Czech, are a first
  version to the letter of DESIGN.md.
- Bounded archives saved over two sittings: the page now says that the
  numbering holds only while nothing is backed up or removed, and how to
  notice that it moved. A code of the list in each archive's name and
  index would let the page notice it by itself (about 40 lines; review
  round 3).
- The M6 checks, M5-KEYRING, gates G1 and G9 and the M0 checks, as before.

## M8

Verified with:

```
scripts/verify --milestone M8 --automated-only   # 73 passed, 0 failed, 0 skipped, exit 0
```

Evidence, the stand-in, what review fixed and the steps of the owner's
checks: [docs/evidence/M8.md](docs/evidence/M8.md). Design:
[ADR 0014](docs/adr/0014-distribution-and-upgrades.md); for whoever runs
a server: [docs/deploy.md](docs/deploy.md).

What works: `scripts/build-server-zip` makes the same ZIP from the same
tree; its `bin/install.php` installs it as the hosting user, without root
or a process of its own, into a subdirectory of `public_html`, and
upgrades it with a 503 `SERVER_UPGRADING` between the migration and the
switch. On a stand-in for shared hosting (Apache, and nginx with the
guide's rules, PHP-FPM, cron by command, all unprivileged) the command
line client claims, backs up, restores, removes, recalls and closes; no
stored object or private file is served; an upgrade during a 600 MiB
upload loses nothing and changes no deadline. `scripts/build-flatpak`
builds the desktop program without network against pinned runtime and
SDK commits into a signed repository with `stable` and `beta`; installed
from it, the sandbox has the manifest's permissions and both programs
start. The program's state carries a version and a newer one is refused.
Bakkit asks once whether to start at login.

Run `20261204T085216Z`, after three rounds of `/code-review medium`.

Decisions taken without asking, all reversible:

- The runtime and SDK are pinned to the commits of 2026-10-26 in an
  installation of the build's own, built with the host's `flatpak build`
  commands: the installed SDK and `org.flatpak.Builder` were two days old.
- No AppStream catalog in the repository: nothing on this computer
  composes one.
- The stand-in keeps the server's default rate limit; the checks wait out
  the minute when the command line meets it.
- Starting at login is asked for on Overview once there are folders.

Open for the owner (none of it blocks M9):

- M8-REAL-HOST, M8-FLATPAK-SESSION, M8-FLATPAK-DESKTOPS: the steps are
  in the evidence.
- M8-RELEASE-KEY: settled on 2026-12-07. The homepage is the public
  repository; the Flatpak goes to the hwnhub channel, signed with its key
  (the owner's choice, 2026-12-04).
- Two nits of review round 3, not done: the new page is copied before the
  migration, so a failed migration leaves it with the old release; a
  tampered list of the page's files could remove a file through a
  symbolic link inside the published directory.
- Proposed, not done: `scripts/build-flatpak` could delete its own test
  key once the repository is signed, instead of leaving it for the next
  build to replace.
- The checks of M0 and M5 to M7, gates G1, G7 and G9, as before.

## After M8: the first real host

The owner's host (FreeBSD, PHP-FPM 8.5.13, FTP and a cron panel that
calls a URL) changed two things that M8 had assumed:

- `link()` and `symlink()` are disabled there. Objects and `config.php`
  are now renamed into place under a lock instead (ADR 0009, section 4).
- The owner asked for a server that needs no database from the hosting.
  The database is now one SQLite file in the base: IMMEDIATE transactions
  in place of row locks, STRICT tables, migrations in one transaction
  ([ADR 0015](docs/adr/0015-sqlite.md)). A probe on the host showed WAL,
  `flock()` and 11 600 concurrent transactions without a lost update.
  The development stack lost its MariaDB container.
- The host has no shell, and its cron panel calls a URL at most every 15
  minutes. The published directory now has a cron address, `cron.php`,
  which runs cron at most once a minute and installs a release the owner
  uploaded and named in `next`, after checking its `SHA256SUMS` (ADR 0014,
  section 4a). `doctor` reports cron as stopped after an hour instead of
  15 minutes.

Verified with `scripts/verify --milestone M8 --automated-only` on the
SQLite port: every check passed except one run of the Rust agent test
`a_second_start_shows_the_first_and_quit_ends_it_cleanly`, a race between
the agent's reply and its show callback, which passed 104 runs before and
5 runs after; the M1 to M7 lists of required tests failed with it,
because cargo stopped at that test binary. `cargo test --workspace` then
passed in full.

## 2026-12-07: findings of earlier work, fixed at the owner's word

- The agent asks for the window before it answers a second start: the
  agent host test raced with the reply about once in a hundred runs, and
  passed 200 runs after.
- `store()` discards its staged file whenever publishing fails, not only
  on an API or a database error.
- Doctor and health fail when `staging/` and `objects/` are on two
  filesystems. Not covered, left as review nits: a mount deeper in either
  tree, and two bind mounts of one filesystem, which share a device
  number while rename() between them copies (the same holds for the
  check in `publish()`).
- The hosting probe trims the names of disabled functions; deploy.md and
  ADR 0003 describe the SQLite database.
- The foreign probe in the FTP root of the owner's host was deleted; a
  copy is in the ignored `temp/`.

## M9

Verified with:

```
scripts/verify --milestone M9 --automated-only   # 83 passed, 0 failed, 0 skipped, exit 0
```

Evidence, the soak, what review fixed and what is open for the owner:
[docs/evidence/M9.md](docs/evidence/M9.md). The threat model:
[docs/threat-model.md](docs/threat-model.md).

What works: every crate shipped has a license that goes with the AGPL,
`THIRD_PARTY_NOTICES` and two CycloneDX SBOMs list them, and both artifacts
carry the notices; the window and the page say where the source is. The
drills recall a removal, shut a stolen device out, restore a lost computer
from the words alone on the command line and in the page, and find damage
on the server without writing a damaged file. Three accounts backed up from
two folders each at once, while read, restored and changed, restore whole
and leave the storage accounting exact. Four minutes of the soak pass in
every run; the day-long run from 2026-12-07 to 2026-12-08 passed, judged by
the owner: the agent between 17 and 20 MiB, 18 open files at most and 4
threads throughout, and the words restore the folder at the end.

Run `20261207T133719Z` at `107a499`, every commit after `/code-review
medium`. Two things were added after the first full run (`20261207T102002Z`,
82 checks):

- The threat model's advice to revoke a lost device with the words had no
  front end. The command line now has `bakkit devices`,
  `revoke-device` and `enroll`, the drills use them, and `docs/deploy.md`
  has a runbook for an account at risk (plan §8). The window does not
  revoke yet.
- The recovery page's WebAssembly named this computer's cargo home, and
  with it the login name, in its panic messages. The build remaps it now,
  and a verifier step checks that nothing shipped names a directory of the
  computer that built it and that the server ZIP is the same bytes when
  built from a clone elsewhere. The owner's host has served a build of
  `67a9f23`, without the path, since 2026-12-07.

After that run, at the owner's word, the evidence describes the machine
the checks ran on as "Linux x86-64" and names no distribution, kernel
build or city, and a step among the first checks of every milestone fails
when a file git tracks or would add, a commit or a tag names this
computer's host name, login or home directory. The next full run has 84
checks.

The same day, at the owner's word, the history was rewritten so that no
commit names the distribution, the kernel build or the city either. Every
commit has a new ID; the commit IDs the docs and the commit messages cite
are the new ones. The logs in `docs/evidence/logs/` from before the rewrite
name the old IDs, and `commit-map-2026-12-07.txt` beside them, not tracked,
maps old to new.

Also after the run: `scripts/rebuild-in-container` builds a commit's server
ZIP again in a pinned Debian 13 container, from a fresh clone, and compares
it with a given ZIP. For `ff2154d` the two were the same bytes, SHA-256
`cfe3cae67ca5833fbe5758a8d27a90929336d403a0efaa7d890620fcf9aee1d7`;
the threat model's open question 5 had not tried that. Whether to sign the
ZIP stays open.

Also after that run: a state directory of the command line belongs to one
account, so one device key no longer serves two accounts and `enroll` no
longer puts aside a key another account still uses (ADR 0008, section 6).
The command-line check of M3 claims another alias with a directory in use
and has a directory from before the rule tied by its next backup that the
server takes.

Also after that run, at the owner's word (threat model, open question 1):
the lifecycle status says how far the server's record goes, and the agent
reports a server that went back (`server-went-back`, a notification too)
and backs up again what it lost. It compares on every lifecycle check and
on every commit, whose numbers a server that went back gives out again.
Two unit tests and a live one (`agent_flows`, now 13) cover it.

Also after that run, at the owner's word (threat model, open question 6):
on a host without a shell the cron address carries out a command of
`admin.php` that the owner uploads as `admin-request`, once, and keeps the
outcome in `admin-result`; `bin/admin.php` and the cron address share the
code (`server/src/Admin`). Two PHPUnit tests and the shell-less hosting
check, which resets a claim and lists the accounts that way, cover it.

Decisions taken without asking, all reversible:

- The soak runs the agent in the test process with a stand-in keyring, not
  the packaged program, so the real keyring is not touched.
- The stress keeps to three accounts: every command derives keys with
  Argon2id at 64 MiB.
- No open question of the threat model is taken as critical: none weakens
  confidentiality, and each needs a decision of the owner's.

Open for the owner:

- The threat model's open questions 2 to 5, 7 and 8; the first and the
  sixth are decided and done.
- `pin-project-lite` 0.2.17 is held by an exception until 2026-12-16; from
  then the dependency check fails until 0.2.19 replaces it.
- The manual checks of M0 and M5 to M8, as before.

## Next step

The plan's automated work is done, and the soak passed. What remains is
the owner's: the manual checks in real sessions and on the real host, and
the threat model's open questions. A release is cut with
`.project-manager/release` when the owner decides.

## Resuming

- Long-running dev stack: `docker compose -f dev/compose.yaml up -d --build`,
  then `docker compose -f dev/compose.yaml exec php php /srv/bakkit/server/bin/migrate.php`.
  It listens on http://127.0.0.1:18480 and has unclaimed test accounts
  (`dev/config.dev.php`); the client tests in
  `crates/agent/tests/account_flows.rs` claim them, so they run once per
  fresh database (`scripts/verify` starts its own). Stop with `docker compose -f dev/compose.yaml down`
  (add `-v` to drop its data).
- `origin` is https://github.com/hawwwran/bakkit (public). Releases go
  through `.project-manager/release`, run by Project Manager: `release`
  tags and makes a GitHub release with the server ZIP, publishes the
  Flatpak to the hwnhub channel if the program changed since the version
  it serves, and puts the server on the owner's host over FTPS, where the
  cron address installs it, if the server changed since the release the
  host runs; `hwnhub` and `deploy` do the last two for an existing tag,
  changed or not. The host's settings are in the gitignored
  `.project-manager/deploy.conf`, the FTP password in `~/.netrc`.
