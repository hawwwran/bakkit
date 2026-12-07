# MUST checklist

Extracted from `IMPLEMENTATION_PLAN.md` v0.4 (section numbers in brackets) and
`AGENT_START.md`. Each MUST names the acceptance tests that prove it and the
milestone that delivers it. Status is `open` until the tests exist and pass;
[traceability.md](traceability.md) has the per-test state.

DRAFT choices are confirmed or changed through ADRs ([adr/](adr/README.md));
open decisions are in [gates.md](gates.md).

## Product and deployment

| ID | Requirement | Tests | Milestone | Status |
|---|---|---|---|---|
| MUST-01 | Full local Linux application in Rust; no Tauri, Electron or desktop webview [1] | P01, P04, build checks | M0, M6 | done (M6, M8): the window is Iced and draws itself, no webview; the Flatpak installs from the signed repository and starts (P01, P04). A real session is the owner's (M8-FLATPAK-SESSION, P01) |
| MUST-02 | Watch and back up multiple user-selected folders to a configurable PHP server URL [1] | F01 to F04, Q05 | M3, M5 | done (M5): several roots are watched and backed up by the background agent to the configured server; choosing them in a window is M6 |
| MUST-03 | Preserve recoverable versions; deduplicate before encryption [1, 6] | R05, Q04, Q10 | M1, M3 | done: deduplication before encryption (M1); versions kept and restorable by commit (M3); retention rules done and switched off until gate G1 (M4) |
| MUST-04 | Never send plaintext file contents or names to the server [1, 2.1] | C07, C12 | M1, M3 | done (M3): no canary in the traffic, the database, the storage or the logs |
| MUST-05 | Browser recovery works with only server address, account identifier and recovery phrase, after every original client and device is lost [1, 11] | C08, W01, W09 | M7 | done (M7) in Chrome: with the device's state and the files deleted, the address, the account name and the words give every file back, hashes equal (W09). Other browsers are a manual check (M7-OTHER-BROWSERS) |
| MUST-06 | Production runs on shared PHP 8.x hosting without root, Docker, a daemon or long-running workers; short cron tasks only [1, 12] | P06, server runtime checks | M0, M8 | done on the stand-in (M8): the ZIP installs and runs unprivileged behind Apache or nginx with cron by command; the real host is pending (M8-REAL-HOST) |
| MUST-07 | AGPL-3.0-or-later: LICENSE, SPDX identifiers, THIRD_PARTY_NOTICES, license review, SBOM, corresponding-source links in desktop and web [1] | P04, verifier header check, M9 license and SBOM steps (`scripts/sbom`), browse flow (the page's link), `screens` (About) | M0, M9 | done: LICENSE and SPDX headers; THIRD_PARTY_NOTICES generated from Cargo.lock and the Rust standard library's notices in the ZIP and the Flatpak; every shipped crate's license checked against an AGPL-compatible list; CycloneDX SBOMs of both artifacts attached to a release; the source linked from About and the page (gate G11) |

## Security model

| ID | Requirement | Tests | Milestone | Status |
|---|---|---|---|---|
| MUST-10 | Client-generated random 256-bit secrets; AES-256-GCM for content and recovery protection; full 128-bit tag [2.1, 6] | C03, C04, C11 | M1 | done and tested (M1) |
| MUST-11 | No plaintext data key or recovery phrase ever reaches the server; secrets not wrapped solely with RSA or classical ECDH [2.1] | C07, C12 | M1, M2 | done: the client half (M1); the claim and session routes carry public keys, signatures and the sealed envelope only (M2); the object routes carry ciphertext only, and no data key, word or seed is on the wire or in a copy of the server (C07, C12, M3) |
| MUST-12 | Confidentiality holds when the whole server dump leaks [2.1] | C12 | M1, M3 | done (M3) as a key-separation test: no client secret in a copy of the whole server |
| MUST-13 | No claim of absolute or whole-application post-quantum security; limits of a compromised host stated honestly [2.1, 2.2] | threat model review | M9 | done (M9): [threat-model.md](threat-model.md), checked against the ADRs and the code; its open questions are the owner's |
| MUST-14 | 256 bits of CSPRNG entropy as a checksummed word phrase; a human password is never accepted as equivalent [5] | C01, C02 | M1 | done and tested (M1) |
| MUST-15 | Envelope retrievable before login, bounded in size and rate, bound to account, repository and epoch; KDF parameters validated before allocation [5] | C05, A10 | M1, M2 | done and tested (M1, M2) |
| MUST-16 | Secrets never in URLs, logs, telemetry, crash reports or shell arguments [5] | C07, W07, URL policy tests | M0 onward | done: a server URL with credentials is refused; the command line takes the words on standard input only; the page keeps nothing in its URL or the browser's storage (W07); nothing secret crosses the wire or is in a copy of the server (C07, C12); there is no telemetry and no crash reporting |
| MUST-17 | Unattended start through the Secret portal and keyring; locked or missing keyring means LOCKED, never a plaintext fallback [5] | C10, P01 | M5 | done (M5) with a keyring the tests control: the keys are in a vault under the Secret portal's secret, and a locked or missing keyring means LOCKED with no other copy of a key. The real portal is the manual check M5-KEYRING; the packaged application is M8 (P01) |
| MUST-18 | The same key and nonce never encrypt different input, across retries, concurrent writers, repairs and rewraps [6] | C11 | M1 | done and tested (M1) |
| MUST-19 | Objects are immutable; no overwrite of ciphertext, manifest or catalog under an existing ID [6] | Q04 | M3 | done (M3) |
| MUST-20 | Restore verifies AEAD, lengths, chunk IDs and order and the whole-file digest before publishing a file [6] | C03, C04, C06 | M1 | done and tested (M1) |

## Accounts and authorization

| ID | Requirement | Tests | Milestone | Status |
|---|---|---|---|---|
| MUST-30 | Stable account and repository IDs separate from the public alias; rename keeps identity [4.1] | A07 | M2 | done and tested (M2) |
| MUST-31 | Exactly one implicit account when none is configured; configuration errors after initialization fail closed [4.1] | A11 | M2 | done and tested (M2) |
| MUST-32 | First claim of a pre-authorized account needs no invite or password; unknown aliases cannot create accounts; claim is atomic [4.2] | A01, A02 | M2 | done and tested (M2) |
| MUST-33 | Admin claim reset isolates the old owner's data and follows delayed deletion [4.2] | A06, D16 | M2, M4 | done (M4): keys, sessions and envelope isolated (M2); the old repository is quarantined for the delay and purged then. No way back for the old owner during the quarantine (ADR 0010, section 15) |
| MUST-34 | Ed25519 through maintained libraries and PHP Sodium; single-use challenges with canonical encoding; only token hashes stored [4.3] | A03, A04 | M2 | done and tested (M2); on the real host by `M0-HOST-PROBE` (2026-12-04) |
| MUST-35 | Production HTTPS mandatory; HTTP only in explicit loopback development mode [4.3] | agent URL tests | M0 | done for the client |
| MUST-36 | Capabilities enforced by the server per role; management actions need a fresh operation-bound authorization [4.3] | A05, A08, A12, A13, A14, W02 | M2, M7 | done and tested for the account, session and device routes (M2); the role tests walk the route table, so the upload, lifecycle and lease routes are in them; over HTTP the read session of the browser's client changes nothing and the management key only what is its own (W02, M7) |

## History and deletion

| ID | Requirement | Tests | Milestone | Status |
|---|---|---|---|---|
| MUST-40 | Retention is computed by the server from server time and opaque IDs; clients cannot shorten protection [7] | R07, R10, R11, R12 | M4 | done (M4); automatic pruning is off until gate G1 is settled |
| MUST-41 | Removing a watched folder never schedules deletion; only an explicit committed tombstone denotes source deletion [7] | R09, D16, F04 | M4, M5 | done (M5): only a committed tombstone starts anything, no route schedules for a root, and removing a root from the agent commits nothing |
| MUST-42 | No client-facing operation immediately destroys committed data: removal, retention, GC, closure, admin API reset and envelope retirement are all delayed by server policy [8.1] | D01, D02, D06, D09, R11 | M4 | done (M4) |
| MUST-43 | The delay is server configuration (14 to 30 days); a later reduction never shortens an established deadline [8.1] | D07 | M0, M4 | done (M4) |
| MUST-44 | Pending, held and closure-frozen data stays recoverable and counts toward quota; full quota never accelerates cleanup [8.1, 9] | D08, Q12 | M3, M4 | done (M4) |
| MUST-45 | Recall creates a hold that the next retention scan cannot undo; recall is valid until the purge transition and then answers TOO_LATE [8.2] | D03, D05 | M4 | done (M4) |
| MUST-46 | Account closure blocks writes, keeps recovery, and is cancellable until purge begins; cancellation does not re-enable devices [8.3] | D10 to D13, D17, A14, W11 | M4, M7 | done (M4) on the server and the command line; a fresh browser exports during a pending closure and cancels it (W11, M7) |
| MUST-47 | Destructive GC suspends on a suspicious clock jump [12] | D18 | M4 | done (M4): a step of more than 24 hours between two cron runs stops removal until the administrator confirms the clock |

## Storage and quota

| ID | Requirement | Tests | Milestone | Status |
|---|---|---|---|---|
| MUST-50 | Per-account quota and global cap over physical ciphertext, protected data, metadata, temporary files and reservations [9] | Q01, Q02, Q12 | M3 | done (M4): stored objects, their rows, reservations and pending, held, frozen and quarantined data |
| MUST-51 | A file is protected only after server commit acknowledgment; an acknowledged commit survives crashes [9, 10] | Q05, Q06 | M3 | done (M3) |
| MUST-52 | Private storage outside the web root; direct URL fetch cannot bypass authorization [12] | verifier private-path check, P06 | M0, M8 | done on the stand-in (M8): the installer refuses storage, release or base inside the published directory, and no address of a stored object is served by Apache or nginx; the real host is pending |
| MUST-53 | Corruption is detected and reported; repair of unique historical data is not promised [13] | W12, scrub tests | M3, M7 | done: a lost object is detected, reported and kept on record (M3); the browser export names each file it could not read whole and never calls such an export complete (W12, M7). A periodic scrub on the server, which the plan allows and does not require, is not there |

## Desktop, browser and distribution

| ID | Requirement | Tests | Milestone | Status |
|---|---|---|---|---|
| MUST-60 | Missing mounts, failed reads and watcher overflow never become mass tombstones [10] | F03, F04 | M5 | done (M5) for a root that is missing, empty or unreadable, an unreadable subdirectory and dropped events. Not covered: a file system mounted below a root that goes away (ADR 0011, section 11) |
| MUST-61 | Restore defaults to a new destination and prevents traversal, absolute paths, NUL, symlink escape and zip-slip [10] | F05, F10 | M3, M5 | done for restore to disk (M1, M3, M5): a new place, traversal, absolute paths, NUL and symlink escape refused, nothing replaced. Restore from the desktop window is M6; the export's archive writer refuses every name a tool could take out of the folder, and the export gives no two versions one name (M7) |
| MUST-62 | Closing the window keeps the agent running; Quit stops it; one instance [10] | F07 | M5, M6 | done (M5, M6): one instance, a second start shows the first; closing the window keeps the agent backing up; Quit ends it (F07) |
| MUST-63 | Browser: no secrets in URL, localStorage or sessionStorage; no third-party scripts, analytics or CDN fonts; restrictive CSP [11] | W05, W07 | M7 | done (M7): keys in the worker's memory only, nothing in the URL or any storage before or after Lock (W07); every request of the page and its worker stays on the server's origin, also with hostile names and files (W05); `script-src 'self' 'wasm-unsafe-eval'`, no inline script |
| MUST-64 | Browser export never loads the account into memory; streaming ZIP64 where available and bounded independent archives otherwise [11] | W03, W04, W08 | M7 | done (M7): 5 GiB written straight into a file within 256 MiB above the browser's baseline (W03); without that, independent archives of at most 256 MiB with an index, a whole account saved through them (W04); the whole history under names of its own (W08). A single file larger than 256 MiB is held whole by a browser that cannot write into a file, and the page says so first |
| MUST-65 | Export and closure are separate decisions; export never closes the account [8.3, 11] | W10, W11 | M7 | done (M7): an export changes nothing on the server; a closure is its own page and dialog with the words and a tick (W10); the export works while a closure is pending (W11) |
| MUST-66 | Linux first (Debian/Ubuntu); GNOME, Cinnamon and KDE tested; window and notification fallback without a tray host [14] | P02, P03, B03 | M6, M8 | partly done (M6, M8): the tray item, its menu and the notifications on a bus of the test's own, and the program without a tray host; the Flatpak's permissions. GNOME, Cinnamon and KDE in real sessions are the owner's (M6-SESSION-*, M8-FLATPAK-DESKTOPS) |
| MUST-67 | Updates through Flatpak tooling only; never overwrite `/app` or run downloaded binaries [14] | P04, P05 | M8 | done (M8): the program has no updater; the package holds only its two programs, installed from a signed repository; a newer state is refused by an older program |
| MUST-68 | `./scripts/verify --milestone Mx` fails on missing prerequisites and skipped required tests [16] | P07 | M0, M8 | done (M8): tested by the verifier itself |
| MUST-69 | Approved name and icon, icon bytes unchanged [DESIGN] | B01, B02 | M0, M6 | done (M6): the icon's hash, its exports and the name in the launcher, window, tray, page and About (B01, B02) |
