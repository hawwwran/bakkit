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
| A01 | M2 |  | not implemented |
| A02 | M2 |  | not implemented |
| A03 | M2 |  | not implemented |
| A04 | M2 | `server/tests/Unit/Ed25519SelfTestTest.php` | groundwork only: real Sodium verification against RFC 8032 vectors (2026-12-03, pass). The challenge protocol itself needs M2. |
| A05 | M2 |  | not implemented |
| A06 | M2 |  | not implemented |
| A07 | M2 |  | not implemented |
| A08 | M2 |  | not implemented |
| A09 | M2 | `crates/agent/src/http.rs` | groundwork only: the client follows no redirects at all. No test with a redirecting server yet (M2). |
| A10 | M2 |  | not implemented |
| A11 | M2 |  | not implemented |
| A12 | M2 |  | not implemented |
| A13 | M2 |  | not implemented |
| A14 | M2, M4 |  | not implemented |

## C: Cryptography and recovery

| ID | Milestone | Test | Latest result |
|---|---|---|---|
| C01 | M1 |  | not implemented |
| C02 | M1 |  | not implemented |
| C03 | M1 |  | not implemented |
| C04 | M1 |  | not implemented |
| C05 | M1 |  | not implemented |
| C06 | M1 |  | not implemented |
| C07 | M1 |  | not implemented |
| C08 | M3 |  | not implemented |
| C09 | M1 |  | not implemented |
| C10 | M5 |  | not implemented |
| C11 | M1 |  | not implemented |
| C12 | M1 |  | not implemented |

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
