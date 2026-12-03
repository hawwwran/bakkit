# Bakkit — acceptance tests

Version 0.4 • 3 December 2026

These are required future tests, not claims that application tests have passed. Implement executable tests with these stable IDs. Use deterministic synthetic fixtures, injected time and independent expected results. Each scenario requires both state assertions and observable behavior; success counts alone are insufficient. Tests for the new lifecycle are mandatory for PHP as well as native/browser integrations.

## R — logical history retention

R01–R06 describe the DRAFT fixed-window policy. Confirm that gate before enabling pruning. Fixtures: E=2026-01-01T00:00:00Z, W=24 hours, N=10, D=30 days. `v[d,n]` means the nth distinct committed version in bucket d. Explicitly record every timestamp in JSON. All clocks are authoritative server clocks.

**Expected sets below are the normal retained set, not the physical storage set.** Versions leaving that set must enter PENDING_COLLECTION and remain recoverable for the protection delay. Include independent assertions for both sets; never reuse these retained-set counts as an immediate-delete expectation.

| ID | Input/action | Expected result |
|---|---|---|
| R01 | v[0,1] at noon; 100 changes in bucket 1 between 12:00 and 13:40; now bucket 1 at 14:00 | Normal set exactly {v[0,1], v[1,91]…v[1,100]}; v[1,1]…v[1,90] still recoverable as pending |
| R02 | R01; advance to start of bucket 2 and run policy | Normal set {v[0,1],v[1,100]}; no new version created without a source change; newly pruned versions receive their own full delay |
| R03 | 100 changes per bucket 0…60; last change each day at noon; now bucket 60 at 23:00 | Normal set: daily v[d,100] for d=31…59; anchor v[30,100]; recent v[60,91]…v[60,100]; exactly 40 IDs; separately verify pending deadlines |
| R04 | Only v[0,1]; now bucket 60 | One live version remains; no 60 artificial manifests |
| R05 | Save identical content 100 times | One content version unless explicitly versioning relevant metadata; no 100 new content objects |
| R06 | Changes immediately before/after a bucket boundary | Last checkpoint from prior bucket, at most ten recent versions from current bucket; document difference from rolling-window semantics |
| R07 | Client clock +/- one year | Same normal/pending sets and deadlines as control run |
| R08 | Crash between closing bucket and scheduling pruning | Restart preserves required anchor/daily versions and never advances deletion deadlines |
| R09 | Explicit source tombstone | Last content remains normally retained until at least D after tombstone; subsequent pruning starts deletion protection, not immediate purge |
| R10 | Another file gets 10,000 changes | First file's policy outcome unaffected |
| R11 | Client lowers N/D or requests immediate removal of protected checkpoint | Server refuses bypass; no physical deletion |
| R12 | Equal timestamps | commit_seq determines ordering consistently across restart |

## A — account identity, authorization and recovery roles

| ID | Required scenario and outcome |
|---|---|
| A01 | 20 concurrent claims with different keys for one allowed alias: one winner, 19 conflicts. Retrying winner's idempotency ID returns the same repository without partial account state. |
| A02 | Unknown alias is rejected without creating account/storage. |
| A03 | Concurrent reuse of one challenge issues at most one session. |
| A04 | Wrong key, account, repository, audience, epoch, scope, expired challenge or altered canonical bytes is rejected. Test real Ed25519 verification in PHP Sodium. |
| A05 | Browser read credential cannot upload, commit, recall, close, cancel closure, change policy or enroll/revoke devices. Attempt every mutation route directly. |
| A06 | Admin claim reset revokes old tokens/keys/uploads; new repository cannot access previous ciphertext or recovery envelope. Prior committed data is quarantined with its full protection and accounted capacity. |
| A07 | Rename empty owner alias to `moje`: same account/repository IDs, envelope decrypts and restored bytes match. `karel` is a separate account. |
| A08 | Device revocation invalidates its tokens and pending authorizations; unrelated authorized devices remain usable. |
| A09 | Cross-origin redirect sends no authorization token/secret to the new origin. |
| A10 | Only bounded public capabilities/account lookup/recovery envelope are available unauthenticated; backup objects remain access-controlled. Confidentiality tests still assume those objects can leak. |
| A11 | Malformed/missing config after initialization fails closed without reopening the implicit owner or closed accounts. |
| A12 | Recovery-management authorization can recall and schedule/cancel closure only with correct scoped, fresh, operation-bound proof; cannot upload, change quota/policy or purge. Device backup credentials cannot close the account. |
| A13 | Old device lost: recovery phrase on fresh client authorizes trusted replacement/revocation without old-device approval. Wrong phrase does not initialize a new account. |
| A14 | During CLOSURE_PENDING, old device tokens and new backup/enrollment requests fail; valid recovery/read credentials still export and cancel closure. After cancellation revoked devices stay revoked until explicit authorization. |

## C — cryptography and recovery

| ID | Required scenario and outcome |
|---|---|
| C01 | Published BIP-39 vectors and randomized 32-byte entropy -> 24 words -> same entropy; native and WASM match. Production RNG is not the deterministic fixture RNG. |
| C02 | Invalid mnemonic checksum is rejected; different syntactically valid phrase produces AEAD failure, not an empty/new account. |
| C03 | Flip header, ciphertext, tag or manifest bits: reject and never publish a partial restore as successful. Verify full 128-bit tag use. |
| C04 | Swap account, repository, type, ID, length or chunk order: reject through AAD/ID/digest validation. |
| C05 | Envelope requests 1 TB KDF memory, integer overflow or unsupported parameters: reject before allocation, within fixed resource limits. |
| C06 | Compressed expansion exceeds declared/policy size: bounded rejection, no OOM. |
| C07 | Plaintext canaries in content/names/paths are absent from server DB, blob files, logs and network request payload plaintext; public aliases are allowed exceptions. |
| C08 | Empty local database/key store plus URL/alias/phrase recovers known bytes, tree and all available history. No hidden dependency on original device. |
| C09 | Rewrap with new phrase preserves data ciphertext; new envelope works. Document/test that an already-copied old envelope plus old phrase still reveals its old keys. Preserve envelopes needed by protected data. |
| C10 | Missing/locked keyring produces LOCKED with no plaintext key-file fallback. |
| C11 | Instrument production object-encryption boundaries in test builds: crash retries, concurrent devices and repair/rewrap simulations never reuse a key/nonce for different input. Same-object retries reuse prepared ciphertext where required. Independent model checks allocation rules and per-key limits. |
| C12 | Simulate full server dump disclosure, including auth data and recovery envelope. Demonstrate that decryption requires separate client secrets and that none are included in the dump/transport payload. This is a key-separation test, NOT empirical proof of AES hardness. |

## Q — quota, storage and transactional correctness

| ID | Required scenario and outcome |
|---|---|
| Q01 | Full quota rejects new reservation with QUOTA_EXCEEDED before accepting unreserved body; existing recovery works. |
| Q02 | 20 concurrent reservations against account cap and multiple accounts against global cap: stored+reserved never exceeds configured limits under the accounting model. |
| Q03 | Declare 1 KiB and send 10 MiB: bounded abort, no unaccounted object. |
| Q04 | Upload existing ID: no overwrite or duplicate permanent capacity. Conflicting ciphertext is rejected or returns existing immutable object according to the normative idempotency contract. |
| Q05 | Crash after each filesystem/SQL publish step: reconciler restores consistency; every acknowledged commit is recoverable. |
| Q06 | Session expiry during upload permits safe renewal/retry without duplicate commit. |
| Q07 | Proven uncommitted orphan cleanup releases capacity only after actual byte deletion. Repeated cron runs never produce negative counters. |
| Q08 | Concurrent GC/commit/download: no published manifest references deleted data; active bounded read leases protect in-progress export. |
| Q09 | External disk exhaustion gives structured failure and no half-published version; available old backups remain readable. |
| Q10 | Two versions share a chunk: collecting one cannot remove it; collecting the last requires all references, delays and leases to be released. |
| Q11 | Huge counts of tiny objects hit bounded batch/object-count limits without exhausting PHP memory. |
| Q12 | Pending, held and closure-frozen bytes remain charged. Full backup quota still allows recall/cancel/read through reserved operational budget. No protected deletion occurs to admit new uploads. |

## D — deletion protection and account closure

Use fake server time and real PHP/SQL transactions. DRAFT default delay P=30 days; also run core boundary cases with P=14 days. Record server timestamps at scheduling, not client-supplied values. Test no physical deletion before eligible_at, even with repeated cron invocations. Tests must inspect actual files and restore bytes, not just row counts.

| ID | Input/action | Expected result |
|---|---|---|
| D01 | Schedule removal of committed version at T | Recoverable through T+P; cannot purge at T+P-1 second. At/after eligibility it can be collected only after reference/lease/state checks. |
| D02 | Retention prunes 90 of 100 committed burst versions | All 90 pending versions and dependencies stay recoverable for P; normal history count can be ten while physical footprint remains larger. |
| D03 | Recall pending version at T+P-1 second | State HELD, pending job invalidated; repeated retention/GC does not immediately requeue it. Explicit release starts fresh P unless normally retained. |
| D04 | Two versions share chunks; only one expires | All still-protected versions restore exactly; shared chunk retained. |
| D05 | Recall races collector at eligibility | One serializable outcome: recall wins with all bytes protected, or collector enters PURGING first and recall returns TOO_LATE. No successful recall with missing bytes. |
| D06 | Repeated schedule, stale generation, client-forged timestamp | Idempotent current schedule; no shortened deadline or stale destructive action. |
| D07 | Admin changes configured delay from 30 to 14 after scheduling | Existing deadline unchanged or extended, never shortened; new requests use 14. Delay outside accepted range fails config validation. |
| D08 | Quota full, pending objects large | New upload rejected; no accelerated collection; recall/read/cancel still work. |
| D09 | Remove/corrupt references to previously committed blob | Reconciler does not classify it as a never-committed temp object and immediately destroy it. Protected manifests/envelopes/catalog remain available. |
| D10 | Schedule account closure with retained, pending and held versions | Account CLOSURE_PENDING; no new commits; whole existing committed graph preserved until closure and any later protected deadlines. History, envelope, export and cancellation available. |
| D11 | Cancel closure just before eligibility on a fresh browser | Account ACTIVE; complete restore succeeds; previously held versions stay held; expired pre-closure candidates do not purge immediately and get a fresh delay if pruning applies. Devices remain revoked. |
| D12 | Repeated closure request or fake client deadline | Same closure generation/deadline; no shortening. At eligible purge start, future cancellation returns TOO_LATE and state is explicit. |
| D13 | Upload commit races closure | Commit ordered before closure is protected; commit ordered after is rejected. Uncommitted staging may be aborted without deleting committed objects. |
| D14 | Export lease overlaps eligible purge | Bounded authorized lease prevents deletion of needed bytes; completion/expiry permits later collection. Renewal/resource limits prevent unbounded unauthenticated leases. |
| D15 | Crash at each pending/recall/closure/purge transition; duplicate workers | Idempotent recovery; no early deletion, double quota release, stale-generation purge or half-cancelled state. |
| D16 | Source deletion, root removal, reset and recovery-envelope retirement | Root removal alone schedules nothing; tombstone follows D then P; admin API reset quarantines; no needed key envelope disappears before protected data. |
| D17 | Account purge completes | Physical bytes/capacity reconciled, envelope/secrets removed, only minimal non-secret replay/closed-ID markers retained; alias not automatically claimable. This test begins only after all applicable deadlines. |
| D18 | Host clock jumps forward unexpectedly; lifecycle notifications | Destructive GC suspends pending clock reconciliation. Schedule/recall/closure/cancel events have persistent status and appropriately aggregated notifications. Offline delivery is not falsely guaranteed. |

## F — filesystem and desktop agent

| ID | Required scenario and outcome |
|---|---|
| F01 | `/a/docs` and `/b/docs` retain distinct roots and do not merge on restore. Overlapping roots are rejected clearly. |
| F02 | Atomic save through temp+rename captures a new version without false destructive deletion. |
| F03 | inotify overflow triggers rescan; final tree equals independent full scan. |
| F04 | Lost mount or permission denied means unavailable, never mass tombstones. |
| F05 | Symlink outside root does not read unselected data; restore cannot escape destination via symlink. |
| F06 | Offline spool exhaustion stays bounded and notifies about missed intermediate versions. |
| F07 | Close GUI keeps agent alive; Quit stops cleanly; relaunch resumes a single instance. |
| F08 | Cache exclusion prevents recursive self-backup. |
| F09 | File changes during read: retry/skip with accurate status; no promise of transactional database backup. |
| F10 | `../`, absolute paths, NUL, Unicode, duplicate ZIP paths and symlink escape are handled safely without writing outside target or silently losing entries. |

## W — browser-only recovery and account exit

| ID | Required scenario and outcome |
|---|---|
| W01 | Real browser/API E2E: unlock, roots, tree, history, individual restore and multi-select ZIP. |
| W02 | Browser read session attempts every mutation route: rejected with no DB change. Separately test management role's allowed and forbidden routes against A12. |
| W03 | 5 GiB synthetic streaming export: output hashes match native restore; measure all worker/WASM/JS memory against M7 budget without buffering the account. |
| W04 | Browser without streaming save: before transfer show bounded independent ZIP export batches, safe index and continuation. Complete entire test account through these batches without installing the desktop app. |
| W05 | HTML/SVG/image/filename injection fixtures execute no attacker script and produce no exfiltration request. |
| W06 | Cancel export stops network/worker work, releases leases and never reports success for partial output. |
| W07 | Lock/timeout clears usable key references; no secrets in localStorage/sessionStorage/URL; new operation requires unlock. |
| W08 | Export all recoverable history includes retained/pending/held versions, lifecycle labels and safe disambiguated paths/index; no omitted version due to filename collision. |
| W09 | Delete original desktop data/device fixtures: URL/alias/phrase alone permit full recovery, closure scheduling and cancellation. |
| W10 | Export completion does not close account. Closure requires a separate explicit confirmation showing server-provided earliest deletion time. |
| W11 | While pending closure, fresh browser can unlock, export and cancel; recall UI first offers cancellation of account closure. No dependency on an old client approval. |
| W12 | Export encounters missing/corrupt object or expired lease: report exact affected items/partial completion; never label a partial account export complete. Data-integrity failures never auto-trigger account closure. |

## P — packaging and real environments

| ID | Required scenario and outcome |
|---|---|
| P01 | Clean Flatpak install/update preserves keyring access, account, roots and SQLite; unlocked keyring needs no repeated phrase. |
| P02 | Ubuntu GNOME with/without tray support, Mint Cinnamon and KDE Plasma: status, notification, launcher fallback, restart and permission-revocation screenshots/evidence. |
| P03 | Portal directory grants survive restart and permit required recursion/watch; revocation means needs_permission, not deleted. |
| P04 | Packaging includes dependencies; no downloaded executable code or private updater overwrites `/app`; update mechanism and user-controlled auto-update limits documented. |
| P05 | Upgrade interrupted during upload: migration/retry safe; old backups readable and deletion deadlines unchanged. |
| P06 | Production ZIP on shared PHP host + cron without Docker/root: claim/backup/restore/recall/closure smoke, private storage direct URL fetch denied. Test actual Sodium verification, not only function existence. |
| P07 | Missing services/prerequisites and skipped mandatory tests produce nonzero verifier exit, never green CI. |

## B — branding

| ID | Required scenario and outcome |
|---|---|
| B01 | Launcher/window/web/About say Bakkit. Source icon bytes match SHA-256 in assets/README.md. No old brand or placeholder. |
| B02 | Deterministic exports at 1024/512/256/128/64/32 px are square, decodable and preserve full composition. Record conversion tool/command. |
| B03 | Derived symbolic tray icon is legible at 16/22/24/32 px on light/dark panels with every badge and HiDPI. Record real-session screenshots, not only image-loading tests. |

## Evidence and verification

For every ID, record executable test path, latest run, environment and result in the implementation traceability matrix. Keep manual tests explicit. Real-session P02/P03/B03 evidence cannot be replaced with mock portals. Integration tests exercise actual production PHP/SQL and Rust code. Use public synthetic fixtures; fuzz findings become regression tests. The planning package validates document consistency and archive integrity only; none of these application acceptance tests is implemented or claimed to pass yet.
