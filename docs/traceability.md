# Acceptance test traceability

Every stable ID from `ACCEPTANCE_TESTS.md` v0.4, the milestone that must deliver
it, the executable test and its latest result. `not implemented` means no test
exists yet; nothing in that state is claimed to work.

Environment of the runs recorded here: see the matching `docs/evidence/Mx.md`.

## R: Logical history retention

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| R01 | M4 | `server/tests/Unit/RetentionPolicyTest.php`, `server/tests/Integration/RetentionTest.php` | pass (M4), policy off by default (gate G1): the normal history is the checkpoint and the last ten; the other ninety are pending and readable |
| R02 | M4 | `server/tests/Unit/RetentionPolicyTest.php`, `server/tests/Integration/RetentionTest.php` | pass (M4), policy off by default (gate G1): one version of the closed window stays, no version is made, the nine pruned now get a full delay of their own |
| R03 | M4 | `server/tests/Unit/RetentionPolicyTest.php`, `server/tests/Integration/LifecycleAccountingTest.php` | pass (M4), policy off by default (gate G1): exactly 40 versions, and over 60 days of churn nothing is removed before its deadline |
| R04 | M4 | `server/tests/Unit/RetentionPolicyTest.php`, `server/tests/Integration/RetentionTest.php` | pass (M4), policy off by default (gate G1) |
| R05 | M4 | `crates/agent/tests/storage_flows.rs` (`a_file_saved_again_as_it_was_makes_no_version`) | pass (M4), against the live server: a file saved again with the content it had makes no version and sends no object; a changed mode makes a version and no new chunk |
| R06 | M4 | `server/tests/Unit/RetentionPolicyTest.php` | pass (M4), policy off by default (gate G1). The difference from a rolling window is written down in ADR 0010, section 2 |
| R07 | M4 | `server/tests/Integration/RetentionTest.php` | pass (M4), policy off by default (gate G1): no request carries a time the server uses |
| R08 | M4 | `server/tests/Integration/RetentionTest.php` | pass (M4), policy off by default (gate G1): a run stopped after any file is continued by the next one, and a deadline once written is not written again |
| R09 | M4 | `server/tests/Unit/RetentionPolicyTest.php`, `server/tests/Integration/RetentionTest.php` | pass (M4), policy off by default (gate G1): content stays for the horizon after its tombstone and then starts the delay |
| R10 | M4 | `server/tests/Integration/RetentionTest.php` | pass (M4), policy off by default (gate G1) |
| R11 | M4 | `server/tests/Integration/RetentionTest.php`, `server/tests/Integration/ManagementTest.php` | pass (M4): no route sets the policy or removes at once; the most a request starts is the server's delay |
| R12 | M4 | `server/tests/Unit/RetentionPolicyTest.php`, `server/tests/Integration/RetentionTest.php` | pass (M4), policy off by default (gate G1) |

## A: Account identity, authorization and recovery roles

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| A01 | M2 | `server/tests/Integration/ClaimTest.php`, `crates/agent/tests/account_flows.rs` | pass (M2): one SQL statement decides the claim; twenty clients claiming at once over HTTP get one success and nineteen conflicts, and the winner's retry gets the first answer |
| A02 | M2 | `server/tests/Integration/ClaimTest.php` | pass (M2): an unknown alias or account ID answers 404 and no row is created |
| A03 | M2 | `server/tests/Integration/SessionTest.php`, `crates/agent/tests/account_flows.rs` | pass (M2): a challenge answered twenty times at once opens one session |
| A04 | M2 | `server/tests/Integration/SessionTest.php`, `server/tests/Unit/SignedMessageFixtureTest.php`, `crates/protocol/tests/signed_messages_fixture.rs` | pass (M2): wrong key, account, repository, server, epoch, scope, expired challenge and altered bytes are rejected; Sodium verifies the Rust client's signatures over bytes both sides build alone |
| A05 | M2 | `server/tests/Integration/ManagementTest.php` | pass (M2) for the routes that exist: read and device credentials are refused on every mutation route. The upload and commit routes (M3) and the routes of ADR 0010 (M4) are in the same test |
| A06 | M2, M4 | `server/tests/Integration/LifecycleTest.php`, `server/tests/Integration/ClosureTest.php` | pass (M2, M4): a reset cuts the old owner off and the retired envelope is not served; the old repository stays in quarantine, charged, for the whole delay and is purged then |
| A07 | M2 | `server/tests/Integration/LifecycleTest.php`, `crates/agent/tests/account_flows.rs`, `scripts/verify` (rename on the running server) | pass (M2): same account and repository ID under `moje`, the envelope opens with the same words, a chunk sealed before the rename opens after it, `karel` is another account |
| A08 | M2 | `server/tests/Integration/ManagementTest.php` | pass (M2): revocation ends the device's sessions and open challenges; other devices keep working |
| A09 | M2 | `crates/client/src/account_client.rs` | pass (M2): two local listeners; for 301, 302, 303, 307 and 308 no request reaches the other origin, with a control that the first origin did receive the token |
| A10 | M2 | `server/tests/Integration/PublicSurfaceTest.php` | pass (M2) for the routes that exist: only capabilities, health, lookup, envelope and challenge answer without a signature or a token; everything readable beyond them needs a session. Bodies are bounded and the routes before authentication are rate limited. Object routes come with M3 |
| A11 | M2 | `server/tests/Integration/LifecycleTest.php` | pass (M2): a configuration that lost an account answers 503 on account routes and creates no implicit owner |
| A12 | M2 | `server/tests/Integration/ManagementTest.php` | pass (M2) for enrollment, revocation and closure: proofs are single use and bound to operation, target and generation; no route sets policy or quota or purges. Removal, recall and release of a version (M4) are bound to their version the same way |
| A13 | M2 | `crates/agent/tests/account_flows.rs`, `server/tests/Integration/ManagementTest.php`, `server/tests/Integration/ClaimTest.php` | pass (M2): with the words alone a new client opens the envelope, enrolls itself and revokes the lost device; other words open nothing and claim nothing |
| A14 | M2, M4 | `server/tests/Integration/LifecycleTest.php`, `crates/agent/tests/account_flows.rs`, `crates/agent/tests/storage_flows.rs` | pass (M2, M4, M7): sessions, enrollment and cancellation; a restore with the recovery words works while the closure is pending, and so does the export in a browser (W11); the end of the delay is D17 |

## C: Cryptography and recovery

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| C01 | M1 | `crates/core/src/phrase.rs`, `crates/core/tests/format_fixtures.rs`, `crates/wasm/tests/parity.rs` | pass (2026-12-03): 8 published 256-bit vectors both ways, pinned word list, random round trips natively and in WebAssembly with the system CSPRNG |
| C02 | M1 | `crates/core/src/phrase.rs`, `crates/core/src/envelope.rs` | pass (2026-12-03): bad checksum refused; other valid words fail authentication and yield no secrets |
| C03 | M1 | `crates/core/src/{aead,object,envelope,end_to_end}.rs`, `crates/agent/src/restore_to_disk.rs` | pass (2026-12-03): every bit of a blob, each field of an envelope and each stored object; a failed restore publishes no file. 128-bit tag only |
| C04 | M1 | `crates/core/src/{object,envelope,end_to_end}.rs` | pass (2026-12-03): other account, repository, epoch, type, ID; swapped blobs; reordered, repeated, dropped and wrong-length chunk references |
| C05 | M1 | `crates/core/src/envelope.rs` | pass (2026-12-03): 1 TiB, `u32::MAX` and zero parameters refused before the KDF runs; in-range changes fail authentication |
| C06 | M1 | `crates/core/src/object.rs` | pass (2026-12-03): a 256 MiB DEFLATE bomb is cut off at the declared length |
| C07 | M1, M3 | `crates/core/src/end_to_end.rs`, `crates/agent/tests/storage_flows.rs`, `scripts/verify` with `scripts/check-server-dump` | pass (M3): core level as before. Through a real server: a proxy records every byte of claim, backup and restore, and no canary from content, file name, directory name or link target is in it; none is in the database dump, MariaDB's own files, the storage directory or the logs of the stack, as bytes, hex or Base64. The account and repository IDs are the control that each of those was really searched |
| C08 | M1, M3 | `crates/core/src/end_to_end.rs`, `crates/agent/tests/storage_flows.rs`, `scripts/verify` (command line on a clean client) | pass (M3): a client with the address, the alias and the words restores the tree as it is and as it was after an earlier commit, with content, modes and times, and reads all twelve versions of the history. The command line does the same from an empty home and environment with no state directory |
| C09 | M1, M2 | `crates/core/src/envelope.rs` | pass (2026-12-03) for the client half: rewrap keeps data ciphertext, the old envelope with the old words still opens. Server keeping the envelopes protected data needs: M2 |
| C10 | M5 | `crates/agent/tests/agent_flows.rs` (`without_the_keyring_the_agent_is_locked_and_no_key_is_anywhere_else`), `crates/core/src/vault.rs`, `scripts/verify` (agent process) | pass (M5) with a keyring that the test controls: without a keyring nothing is set up and the account stays unclaimed; with a locked, missing or different keyring the agent is LOCKED, backs nothing up and says why; no file of the state directory contains a key; unlocked again, it backs up without anyone typing anything. The built binary without a session bus shows no recovery words and writes no vault. The real Secret portal is the manual check M5-KEYRING |
| C11 | M1 | `crates/core/src/{aead,object,end_to_end}.rs`, `fixtures/format-v1/reference.php` | pass (2026-12-03): encryption boundary instrumented in test builds; retries, 4 concurrent devices, repair and rewrap; ledger checked against the per-key rules; the PHP implementation recomputes every nonce of the Rust-sealed fixture |
| C12 | M1, M3 | `crates/core/src/{envelope,end_to_end}.rs`, `crates/agent/tests/storage_flows.rs`, `scripts/check-server-dump` | pass (M3) as a key-separation test: the recovery words and the seeds of the device, read and management keys are in no part of a copy of the whole server and in nothing that crossed the wire. Not a statement about the strength of the encryption |

## Q: Quota, storage and transactional correctness

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| Q01 | M3 | `server/tests/Integration/QuotaTest.php`, `crates/agent/tests/storage_flows.rs` | pass (M3): a plan that does not fit is refused as a whole with `QUOTA_EXCEEDED` and the two numbers before any object body is accepted; an object that was not planned is refused before its body is read; restore of what is stored keeps working |
| Q02 | M3 | `server/tests/Integration/QuotaTest.php`, `crates/agent/tests/storage_flows.rs` | pass (M3): 20 processes planning at once against one account's quota, and several accounts against the server's limit, never push stored plus reserved over a limit; over HTTP 20 backups at once fill a 4 MiB quota, every refusal is one that would not have fitted, and stored equals what was acknowledged |
| Q03 | M3 | `server/tests/Integration/UploadTest.php` | pass (M3): 1 KiB planned and 10 MiB sent is refused on `Content-Length` before reading; a body longer than announced is read to the planned length plus one byte and dropped; no row, no file, no charge |
| Q04 | M3 | `server/tests/Integration/UploadTest.php` | pass (M3): an existing ID is answered `stored` and charged once; other ciphertext under the same ID leaves the first object's bytes in place |
| Q05 | M3 | `server/tests/Integration/CrashRecoveryTest.php` | pass (M3): a crash injected at each step of publication, commit, abort and purge, with and without a client retry; the reconciler brings rows, files and sums back in line, and every acknowledged commit restores |
| Q06 | M3 | `server/tests/Integration/UploadTest.php`, `crates/client/src/connection.rs` | pass (M3): an upload continues under a new session and commits once; a repeated commit returns the first answer; the client reopens an expired session once and repeats the request |
| Q07 | M3 | `server/tests/Integration/ReconcilerTest.php` | pass (M3): an orphan's charge is released only after its file is gone, also when the removal fails first; repeated runs change nothing and no counter goes below zero |
| Q08 | M3, M4 | `server/tests/Integration/ReconcilerTest.php`, `server/tests/Integration/DeletionProtectionTest.php`, `server/tests/Integration/CollectionCrashTest.php` | pass (M3, M4): neither collection takes what a version or an open upload needs, and a read lease holds the collection of committed data back |
| Q09 | M3 | `server/tests/Integration/QuotaTest.php` | pass (M3): free space below the operational reserve answers `STORAGE_UNAVAILABLE` and reserves nothing; an object that cannot be written leaves no half-published object and can be sent again; reading keeps working |
| Q10 | M3, M4 | `server/tests/Integration/ReconcilerTest.php`, `server/tests/Integration/DeletionProtectionTest.php` | pass (M3, M4): a chunk two versions share stays while one of them does and goes with the last one, after its delay |
| Q11 | M3 | `server/tests/Integration/UploadTest.php`, `server/tests/Integration/ReconcilerTest.php` | pass (M3): 256 objects and 8192 references per plan, 100000 objects per upload, 256 versions per commit, 1000 versions per page; the reconciler's scans go in batches with a cursor |
| Q12 | M3, M4 | `server/tests/Integration/QuotaTest.php`, `server/tests/Integration/LifecycleAccountingTest.php` | pass (M3, M4): pending, held and frozen bytes stay charged; a full account can still recall, read and cancel; nothing is collected to admit an upload |

## D: Deletion protection and account closure

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| D01 | M4 | `server/tests/Integration/DeletionProtectionTest.php`, `crates/agent/tests/storage_flows.rs` | pass (M4): readable one second before the deadline, collected after it; over HTTP the deadline is 30 days ahead and the version restores |
| D02 | M4 | `server/tests/Integration/DeletionProtectionTest.php` | pass (M4) |
| D03 | M4 | `server/tests/Integration/DeletionProtectionTest.php`, `crates/agent/tests/storage_flows.rs` | pass (M4): held until released, not scheduled again by retention; a release ends in retained or in a full new delay |
| D04 | M4 | `server/tests/Integration/DeletionProtectionTest.php` | pass (M4) |
| D05 | M4 | `server/tests/Integration/CollectionCrashTest.php` | pass (M4), with two processes: the recall keeps every byte or answers `TOO_LATE` |
| D06 | M4 | `server/tests/Integration/DeletionProtectionTest.php`, `server/tests/Integration/ManagementTest.php` | pass (M4): a repeated request keeps the deadline, a stale generation is refused, no request carries a time |
| D07 | M4 | `server/tests/Integration/DeletionProtectionTest.php`, `server/tests/Unit/ConfigTest.php::testDeletionProtectionDaysRange` | pass (M4): a shorter delay shortens no deadline, a longer one extends it, configuration outside 14 to 30 days is rejected |
| D08 | M4 | `server/tests/Integration/DeletionProtectionTest.php` | pass (M4) |
| D09 | M4 | `server/tests/Integration/DeletionProtectionTest.php` | pass (M4): a committed object without references is left alone by the reconciler and by the collector. It is not reported anywhere yet (ADR 0010, section 15) |
| D10 | M4 | `server/tests/Integration/ClosureTest.php`, `crates/agent/tests/storage_flows.rs` | pass (M4): on the server with retained, pending and held versions; over HTTP history and restore work with the recovery words alone. The export in the browser during a closure is W11 (M7) |
| D11 | M4, M7 | `server/tests/Integration/ClosureTest.php`, `crates/agent/tests/storage_flows.rs` | pass (M4, M7): on the server, with a client that has only the recovery words, and in a fresh browser (W11) |
| D12 | M4 | `server/tests/Integration/ClosureTest.php` | pass (M4) |
| D13 | M4 | `server/tests/Integration/ClosureTest.php` | pass (M4) in one process: both orders under the account's row lock. Not run as a race of two processes |
| D14 | M4 | `server/tests/Integration/DeletionProtectionTest.php`, `crates/client/src/read_lease.rs`, `crates/agent/src/restore_tree.rs` | pass (M4): a lease holds collection back, ends by itself, cannot be renewed past 72 hours, four per account, read session needed; the client's restore holds and renews one |
| D15 | M4 | `server/tests/Integration/CollectionCrashTest.php` | pass (M4): a stop at each step of version collection, closure and quarantine purge, and several workers at once |
| D16 | M4 | `server/tests/Integration/DeletionProtectionTest.php`, `server/tests/Integration/ClosureTest.php` | pass (M4) for tombstones, claim reset and the envelope. Root removal (M5, `crates/agent/tests/agent_flows.rs`): a root removed from the agent and then deleted from the disk makes no tombstone and no pending version, over an hourly rescan; no route schedules anything for a root |
| D17 | M4 | `server/tests/Integration/ClosureTest.php` | pass (M4) |
| D18 | M4 | `server/tests/Integration/DeletionProtectionTest.php`, `server/tests/Integration/DiagnosticsTest.php`, `crates/client/src/connection.rs` | pass (M4): a clock step stops removal until `accept-clock`; every change leaves an event a client reads later. The window lists them under Activity and keeps a banner up for pending versions and a pending closure (M6, `crates/desktop/src/facts.rs`, `crates/desktop/tests/window_flows.rs`) |

## F: Filesystem and desktop agent

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| F01 | M5 | `crates/agent/tests/agent_flows.rs` (`folders_with_the_same_name_are_two_roots_and_overlapping_ones_are_refused`) | pass (M5), against the live server: `/a/docs` and `/b/docs` are two roots with IDs of their own and restore into two directories; the same folder again, a folder inside a root, one that contains a root and the agent's own directory are refused with a message that names both paths |
| F02 | M5 | `crates/agent/tests/agent_flows.rs` (`a_save_by_rename_is_a_new_version_and_never_a_deletion`), `crates/agent/src/agent/local_state.rs` | pass (M5), live, with the kernel's change notifications: a save through a temporary file and a rename makes one new version of the same file and no deletion, also when the agent looks between the two steps; the temporary file never reaches the server; a real deletion is recorded after the grace period |
| F03 | M5 | `crates/agent/tests/agent_flows.rs` (`after_the_kernel_dropped_events_a_rescan_finds_what_a_full_scan_finds`), `crates/agent/src/agent/watch.rs` | pass (M5), live: more events than the kernel's queue holds, with a deletion, a new directory of twenty files and a change in the middle of them; afterwards the files on the server equal a walk of the directory and exactly one deletion is recorded |
| F04 | M5 | `crates/agent/tests/agent_flows.rs` (`a_folder_that_went_away_records_no_deletion_until_the_user_says_so`) | pass (M5), live: a root that is missing, one that lists as empty and one that cannot be read record no deletion over hours of rescans and are reported as unavailable; a subdirectory that cannot be read hides its files without deleting them; the files come back unchanged without a new version; after `confirm-empty-root` the deletions are recorded. A file system mounted below a root is not covered (ADR 0011, section 11) |
| F05 | M5 | `crates/agent/src/agent/engine.rs`, `crates/agent/src/restore_to_disk.rs` | pass (M5): links to a file, to a directory and to nothing are backed up as links and nothing of what they point to is stored; a folder replaced by a link to a folder with files of the same names brings nothing from there, for a queued path as for a rescan; a restore writes a link as a link and refuses a path that goes through one |
| F06 | M5 | `crates/agent/tests/agent_flows.rs` (`offline_changes_wait_in_a_bounded_spool_and_what_did_not_fit_is_said`, `a_captured_version_that_was_damaged_on_the_device_is_not_sent`), `crates/agent/src/agent/spool.rs` | pass (M5), live: offline changes are captured as ciphertext within the budget, survive a restart and are committed in order when the server is back; a file larger than the budget is never captured and "2 changes to 1 file were not captured" is reported; a damaged spool file is not sent and the file is backed up as it is. M6: the missed versions are a notification, told once (`presence::tests::missed_versions_are_told_once_until_the_notice_is_dismissed`) |
| F07 | M5 | `crates/agent/tests/agent_host.rs`, `scripts/verify` (agent process) | pass (M5) for the process without a window: a second start is refused as an agent, asks the first to show itself and exits with success; `quit` ends the agent and removes its socket; started again it has its roots; a killed agent's leftover socket does not keep the next one out. The same with the built `bakkit-desktop --background` and `bakkit agent`. M6, with the window: the first close says that Bakkit goes on and later ones just close (`update::tests::the_first_close_explains_and_later_ones_just_close`); the live flow backs a file up with the window closed and resumes after Quit and a new start (`crates/desktop/tests/window_flows.rs`); the built program on a virtual display keeps its agent through a close confirmed from the keyboard, shows its window again on a second start and ends on `bakkit agent quit`; Quit in the tray's menu ends it (`scripts/verify`, the two M6 process checks) |
| F08 | M5 | `crates/agent/src/agent/engine.rs` | pass (M5): with the whole home directory selected, the agent's state directory and spool are not backed up and the spool does not grow over five rounds; another application's files beside them are |
| F09 | M5 | `crates/agent/src/agent/engine.rs` | pass (M5): a file that differs after it was read makes no version; it is read again after 5 and 30 seconds and then reported as changing, with the statement that the server's version is an older one. ADR 0011, section 7 says what this does not promise for a database an application has open |
| F10 | M5 | `crates/core/src/manifest.rs`, `crates/agent/src/restore_to_disk.rs` | pass (M5) for restore to disk: `../`, absolute paths, empty and dot components and NUL are refused when a manifest is written, when one is decoded and when a hand-built one is restored; names that look alike in Unicode, or look like paths, are each restored as themselves; nothing existing is replaced. In an export no two versions get one name in an archive and the writer refuses a name a tool could take out of the folder (M7: `crates/client/src/export.rs`, `crates/core/src/zip.rs`) |

## W: Browser-only recovery and account exit

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| W01 | M7 | `scripts/browser-flows` (`browse`), `crates/client/src/export.rs`, `crates/core/src/zip.rs` | pass (M7): headless Chrome against the PHP server, with the mouse and again with the keyboard alone: unlock with the words, two roots, the tree, a preview, one file downloaded, a file and a folder as a ZIP, an older version from History; every hash equals the file backed up, `unzip -t` and Python's `zipfile` read the archive |
| W02 | M7 | `server/tests/Integration/ManagementTest.php`, `crates/agent/tests/storage_flows.rs` | pass (M7): on the server a read and a device token are refused on every route that changes something (a read lease excepted, which only delays removal for a bounded time) and the account's rows are the same afterwards; no route changes policy or quota or removes data at once. Over HTTP the read session of the browser's client is refused upload, commit, removal and closure with nothing changed, and the management key recalls, releases, schedules and cancels and can neither upload nor commit nor shorten a delay |
| W03 | M7 | `scripts/browser-flows` (`large`) | pass (M7): 5.0 GiB in 102 files (one of 4.25 GiB) written straight into a file by Chrome; each file's SHA-256 equals the native restore's; Chrome's whole process tree stays within 256 MiB of its size before the export |
| W04 | M7 | `scripts/browser-flows` (`batches`), `crates/client/src/export.rs` | pass (M7): without `showSaveFilePicker` the page shows four archives with sizes before anything is transferred, saves the list, then each archive by itself as a download, from the third on after a new unlock in a new browser; together they hold every file once, each archive is whole by itself with its index, and a 300 MiB file gets an archive of its own |
| W05 | M7 | `scripts/browser-flows` (`injection`), `crates/core/src/zip.rs`, `crates/client/src/export.rs` | pass (M7): names with markup, quotes, control characters and a right-to-left override are shown as text; an HTML and an SVG file with scripts are previewed as text and downloaded as files, a PNG as a picture; no script ran, no element appeared, and every request of the page and its worker stayed on the server's origin |
| W06 | M7 | `scripts/browser-flows` (`cancel`), `crates/client/src/export.rs` | pass (M7): Cancel in mid-archive: no further object is requested, the lease is gone from the server, nothing is saved and the archive is shown as cancelled, never as saved. An export written to a file and stopped ends as a valid archive whose index says it is not complete (unit test) |
| W07 | M7 | `scripts/browser-flows` (`lock`) | pass (M7): Lock and the inactivity timer end the worker and empty the page; `localStorage`, `sessionStorage`, cookies, IndexedDB, caches and the URL hold nothing before or after; after either, nothing can be read until the words are typed again |
| W08 | M7 | `scripts/browser-flows` (`history`), `crates/client/src/export.rs` | pass (M7): an account with a kept, a pending and a held version of one path and a deleted file: the history export holds every version under a name of its own that carries the commit and the state, and the index lists each with its IDs, state, size and SHA-256. Names that would collide in an archive, and versions that cannot be exported, are unit tests of the plan |
| W09 | M7 | `scripts/browser-flows` (`exit`) | pass (M7): the device's state directory and the files are deleted first; a fresh browser with the address, the alias and the words exports everything (hashes equal), schedules the closure and cancels it |
| W10 | M7 | `scripts/browser-flows` (`exit`) | pass (M7): after a whole export the account is as it was; closing is its own page and dialog with the account and server by name, the earliest removal time from the server's time and delay, the words and a tick, and the server's own time is shown afterwards |
| W11 | M7 | `scripts/browser-flows` (`exit`) | pass (M7): while the closure is pending a fresh browser unlocks, shows the closure, exports the history and cancels; keeping a version first offers to cancel the closure, before any words are asked; no device takes part |
| W12 | M7 | `scripts/browser-flows` (`broken`), `crates/client/src/export.rs` | pass (M7): one chunk removed from the server's storage and one damaged: the export goes on, the page and the index name exactly the two files and say NOT complete, the other files are whole, the account is not closed; a file whose record is lost is announced in Files and marked in History. A server that stops answering and an export without a lease for all of it are unit tests of the same engine |

## P: Packaging and real environments

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| P01 | M8 |  | not implemented |
| P02 | M6 | `crates/platform-linux/tests/desktop_bus.rs`, `scripts/verify` (the two M6 process checks), manual checks `M6-SESSION-GNOME`, `M6-SESSION-CINNAMON`, `M6-SESSION-KDE` | partial (M6): the tray item, its menu and the notifications are exercised on a bus of the test's own with a stand-in host and portal; the built program runs with a tray item on a bus without a host, and with its real window on a virtual display without a bus, which is the launcher-and-window fallback. The sessions themselves, with screenshots, are the owner's and pending |
| P03 | M6 | `crates/agent/tests/agent_flows.rs` (`a_folder_that_went_away_records_no_deletion_until_the_user_says_so`), manual check `M6-PORTAL-FOLDER` | partial (M6): a folder that cannot be read is shown as unavailable and records no deletion until the user says so (F04); the window adds folders through the FileChooser portal. Whether a grant survives a restart and what a revocation looks like inside a Flatpak sandbox needs a real session and the package of M8: pending |
| P04 | M8 |  | not implemented |
| P05 | M8 |  | not implemented |
| P06 | M8 |  | not implemented |
| P07 | M0 | `scripts/verify` | partial: M0 verifier fails on missing prerequisites, failed checks and skipped PHPUnit tests (2026-12-03). Extended with each milestone. |

## B: Branding

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| B01 | M6 | `scripts/verify` steps "approved icon is unchanged" and "M6 launcher, window, web page and About say Bakkit"; `crates/desktop/tests/screens.rs` | pass (M6): the source icon's SHA-256 is checked; the desktop entry validates and names Bakkit and the application ID's icon; the window's title, the tray item, the web page and About say Bakkit |
| B02 | M6 | `scripts/export-icons`, `scripts/verify` step "M6 icon exports are what the recorded command makes of the approved icon" | pass (M6): six square, opaque PNGs at 1024, 512, 256, 128, 64 and 32 px, none larger than the 1254 px source, byte for byte what the recorded command makes. Tool and command: `assets/README.md` |
| B03 | M6 | `assets/tray/`, `scripts/verify` step "M6 tray icons draw and differ at 16, 22, 24 and 32 px, light and dark", manual checks `M6-SESSION-*` | partial (M6): seven symbolic icons, each drawn at the four sizes in a light and a dark panel's colour, none empty or filled, no two alike (the check found the first offline badge too close to the problem badge at 16 px; it was redrawn). Screenshots from real panels, HiDPI included, are the owner's and pending |
