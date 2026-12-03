# ADR 0005: Verification and evidence

Status: accepted (2026-12-03).

## Decision

- `./scripts/verify --milestone Mx` is the only way a milestone is declared
  passed. It starts its own copy of the development stack under a unique
  Compose project name and a free loopback port, runs the milestone's checks
  and removes the stack and its volumes again. It never touches the
  developer's long-running `bakkit-dev` stack or its data.
- Every check is required. A missing prerequisite, a failed check or a skipped
  test makes the exit status non-zero. PHPUnit is configured to fail on
  skipped, incomplete and risky tests.
- Checks that need a real desktop session or the real hosting cannot be
  automated. They are listed in `docs/evidence/manual-checks.toml` with a
  status. The verifier fails while any check of the milestone is not `passed`.
  `--automated-only` (used by CI) runs the automated checks alone and says in
  its last line that the milestone is not complete.
- `docs/evidence/Mx.md` records commit, date, tool versions, commands, counts
  and remaining limitations for each milestone. Verifier logs are written to
  `docs/evidence/logs/` (not committed).
- `docs/traceability.md` maps every acceptance ID to its test and its latest
  result.

## Later milestones

Lifecycle tests need server time under test control across real HTTP requests.
How the fake clock reaches PHP-FPM without becoming a production back door is
decided in the ADR for M4.
