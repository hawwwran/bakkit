# Acceptance test traceability

Every stable ID from `ACCEPTANCE_TESTS.md` v0.4, the milestone that must deliver
it, the executable test and its latest result. `not implemented` means no test
exists yet; nothing in that state is claimed to work.

Environment of the runs recorded here: see the matching `docs/evidence/Mx.md`.

## R: Logical history retention

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| R01 | M4 |  | not implemented |
| R02 | M4 |  | not implemented |
| R03 | M4 |  | not implemented |
| R04 | M4 |  | not implemented |
| R05 | M4 |  | not implemented |
| R06 | M4 |  | not implemented |
| R07 | M4 |  | not implemented |
| R08 | M4 |  | not implemented |
| R09 | M4 |  | not implemented |
| R10 | M4 |  | not implemented |
| R11 | M4 |  | not implemented |
| R12 | M4 |  | not implemented |

## A: Account identity, authorization and recovery roles

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| A01 | M2 | `server/tests/Integration/ClaimTest.php`, `crates/agent/tests/account_flows.rs` | pass (M2): one SQL statement decides the claim; twenty clients claiming at once over HTTP get one success and nineteen conflicts, and the winner's retry gets the first answer |
| A02 | M2 | `server/tests/Integration/ClaimTest.php` | pass (M2): an unknown alias or account ID answers 404 and no row is created |
| A03 | M2 | `server/tests/Integration/SessionTest.php`, `crates/agent/tests/account_flows.rs` | pass (M2): a challenge answered twenty times at once opens one session |
| A04 | M2 | `server/tests/Integration/SessionTest.php`, `server/tests/Unit/SignedMessageFixtureTest.php`, `crates/protocol/tests/signed_messages_fixture.rs` | pass (M2): wrong key, account, repository, server, epoch, scope, expired challenge and altered bytes are rejected; Sodium verifies the Rust client's signatures over bytes both sides build alone |
| A05 | M2 | `server/tests/Integration/ManagementTest.php` | pass (M2) for the routes that exist: read and device credentials are refused on every mutation route. Upload, commit and recall routes come with M3 and M4 and join this test then |
| A06 | M2 | `server/tests/Integration/LifecycleTest.php` | pass (M2) for keys, tokens, challenges and the envelope: a reset cuts the old owner off and the retired envelope is not served. Upload reservations and quarantined data need M3 and M4 |
| A07 | M2 | `server/tests/Integration/LifecycleTest.php`, `crates/agent/tests/account_flows.rs`, `scripts/verify` (rename on the running server) | pass (M2): same account and repository ID under `moje`, the envelope opens with the same words, a chunk sealed before the rename opens after it, `karel` is another account |
| A08 | M2 | `server/tests/Integration/ManagementTest.php` | pass (M2): revocation ends the device's sessions and open challenges; other devices keep working |
| A09 | M2 | `crates/agent/src/account_client.rs` | pass (M2): two local listeners; for 301, 302, 303, 307 and 308 no request reaches the other origin, with a control that the first origin did receive the token |
| A10 | M2 | `server/tests/Integration/PublicSurfaceTest.php` | pass (M2) for the routes that exist: only capabilities, health, lookup, envelope and challenge answer without a signature or a token; everything readable beyond them needs a session. Bodies are bounded and the routes before authentication are rate limited. Object routes come with M3 |
| A11 | M2 | `server/tests/Integration/LifecycleTest.php` | pass (M2): a configuration that lost an account answers 503 on account routes and creates no implicit owner |
| A12 | M2 | `server/tests/Integration/ManagementTest.php` | pass (M2) for enrollment, revocation and closure: proofs are single use and bound to operation, target and generation; no route sets policy or quota or purges. Recall comes with M4 |
| A13 | M2 | `crates/agent/tests/account_flows.rs`, `server/tests/Integration/ManagementTest.php`, `server/tests/Integration/ClaimTest.php` | pass (M2): with the words alone a new client opens the envelope, enrolls itself and revokes the lost device; other words open nothing and claim nothing |
| A14 | M2, M4 | `server/tests/Integration/LifecycleTest.php`, `crates/agent/tests/account_flows.rs` | pass (M2) for sessions, enrollment and cancellation. Export during pending closure needs M3 and M7; the end of the delay needs M4 |

## C: Cryptography and recovery

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| C01 | M1 | `crates/core/src/phrase.rs`, `crates/core/tests/format_fixtures.rs`, `crates/wasm/tests/parity.rs` | pass (2026-12-03): 8 published 256-bit vectors both ways, pinned word list, random round trips natively and in WebAssembly with the system CSPRNG |
| C02 | M1 | `crates/core/src/phrase.rs`, `crates/core/src/envelope.rs` | pass (2026-12-03): bad checksum refused; other valid words fail authentication and yield no secrets |
| C03 | M1 | `crates/core/src/{aead,object,envelope,end_to_end}.rs`, `crates/agent/src/restore_to_disk.rs` | pass (2026-12-03): every bit of a blob, each field of an envelope and each stored object; a failed restore publishes no file. 128-bit tag only |
| C04 | M1 | `crates/core/src/{object,envelope,end_to_end}.rs` | pass (2026-12-03): other account, repository, epoch, type, ID; swapped blobs; reordered, repeated, dropped and wrong-length chunk references |
| C05 | M1 | `crates/core/src/envelope.rs` | pass (2026-12-03): 1 TiB, `u32::MAX` and zero parameters refused before the KDF runs; in-range changes fail authentication |
| C06 | M1 | `crates/core/src/object.rs` | pass (2026-12-03): a 256 MiB DEFLATE bomb is cut off at the declared length |
| C07 | M1, M3 | `crates/core/src/end_to_end.rs` | core level pass (2026-12-03): no canary from content, names, paths or link targets in any stored object or ID. Server database, logs and request payloads: M3 |
| C08 | M1, M3 | `crates/core/src/end_to_end.rs` | core level pass (2026-12-03): words, public IDs and stored objects restore the bytes. Tree and history through a real server: M3 |
| C09 | M1, M2 | `crates/core/src/envelope.rs` | pass (2026-12-03) for the client half: rewrap keeps data ciphertext, the old envelope with the old words still opens. Server keeping the envelopes protected data needs: M2 |
| C10 | M5 |  | not implemented |
| C11 | M1 | `crates/core/src/{aead,object,end_to_end}.rs`, `fixtures/format-v1/reference.php` | pass (2026-12-03): encryption boundary instrumented in test builds; retries, 4 concurrent devices, repair and rewrap; ledger checked against the per-key rules; the PHP implementation recomputes every nonce of the Rust-sealed fixture |
| C12 | M1, M3 | `crates/core/src/{envelope,end_to_end}.rs` | pass (2026-12-03) for objects and envelope: no secret in the dump, guessed words and keys fail closed. Auth data in the dump: M3 |

## Q: Quota, storage and transactional correctness

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| Q01 | M3 |  | not implemented |
| Q02 | M3 |  | not implemented |
| Q03 | M3 |  | not implemented |
| Q04 | M3 |  | not implemented |
| Q05 | M3 |  | not implemented |
| Q06 | M3 |  | not implemented |
| Q07 | M3 |  | not implemented |
| Q08 | M3 |  | not implemented |
| Q09 | M3 |  | not implemented |
| Q10 | M3 |  | not implemented |
| Q11 | M3 |  | not implemented |
| Q12 | M3 |  | not implemented |

## D: Deletion protection and account closure

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| D01 | M4 |  | not implemented |
| D02 | M4 |  | not implemented |
| D03 | M4 |  | not implemented |
| D04 | M4 |  | not implemented |
| D05 | M4 |  | not implemented |
| D06 | M4 |  | not implemented |
| D07 | M4 | `server/tests/Unit/ConfigTest.php::testDeletionProtectionDaysRange` | partial: configuration outside 14 to 30 days is rejected (2026-12-03, pass). Deadline behaviour after a policy change needs M4. |
| D08 | M4 |  | not implemented |
| D09 | M4 |  | not implemented |
| D10 | M4 |  | not implemented |
| D11 | M4 |  | not implemented |
| D12 | M4 |  | not implemented |
| D13 | M4 |  | not implemented |
| D14 | M4 |  | not implemented |
| D15 | M4 |  | not implemented |
| D16 | M4 |  | not implemented |
| D17 | M4 |  | not implemented |
| D18 | M4 |  | not implemented |

## F: Filesystem and desktop agent

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| F01 | M5 |  | not implemented |
| F02 | M5 |  | not implemented |
| F03 | M5 |  | not implemented |
| F04 | M5 |  | not implemented |
| F05 | M5 |  | not implemented |
| F06 | M5 |  | not implemented |
| F07 | M5 |  | not implemented |
| F08 | M5 |  | not implemented |
| F09 | M5 |  | not implemented |
| F10 | M5 |  | not implemented |

## W: Browser-only recovery and account exit

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| W01 | M7 |  | not implemented |
| W02 | M7 |  | not implemented |
| W03 | M7 |  | not implemented |
| W04 | M7 |  | not implemented |
| W05 | M7 |  | not implemented |
| W06 | M7 |  | not implemented |
| W07 | M7 |  | not implemented |
| W08 | M7 |  | not implemented |
| W09 | M7 |  | not implemented |
| W10 | M7 |  | not implemented |
| W11 | M7 |  | not implemented |
| W12 | M7 |  | not implemented |

## P: Packaging and real environments

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| P01 | M8 |  | not implemented |
| P02 | M6 |  | not implemented |
| P03 | M6 |  | not implemented |
| P04 | M8 |  | not implemented |
| P05 | M8 |  | not implemented |
| P06 | M8 |  | not implemented |
| P07 | M0 | `scripts/verify` | partial: M0 verifier fails on missing prerequisites, failed checks and skipped PHPUnit tests (2026-12-03). Extended with each milestone. |

## B: Branding

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| B01 | M6 | `scripts/verify` step "approved icon is unchanged" | partial: source icon SHA-256 checked (2026-12-03, pass). Launcher, window, web and About strings need M6. |
| B02 | M6 |  | not implemented |
| B03 | M6 |  | not implemented |
