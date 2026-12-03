# Bakkit — instructions for the implementation agent

Version 0.4 • 3 December 2026

Implement Bakkit using IMPLEMENTATION_PLAN.md, ACCEPTANCE_TESTS.md and DESIGN.md. Read all three before coding. README.md identifies the package contents. This is an implementation specification, not an existing application. The approved product name is Bakkit, technical name `bakkit`, license AGPL-3.0-or-later. Use `assets/bakkit-icon-approved.webp` without redesigning it. `desktop-concept.svg` is illustrative, not running UI.

## Non-negotiable direction

1. Build a full Rust Linux desktop app without Tauri/Electron/webview. Iced is the proposed GUI. The PHP server runs on ordinary shared hosting without root or a backend daemon. Docker is for development/CI.
2. Separate confidentiality from availability. Assume the entire server dump can leak: only clients possess content/decryption keys. Use AES-256-GCM and a generated 256-bit recovery secret. Argon2id derives an envelope key; it does not add entropy or make weak passwords post-quantum.
3. Use Ed25519 for v1 authentication through maintained libraries and PHP Sodium. ML-DSA, hybrid signatures and a new shared-secret authentication protocol are not required. Do not claim the entire application/TLS is post-quantum. Do not implement crypto primitives yourself.
4. First claim of an admin-allowed account is intentionally invitation-free. Public alias is not a password; after claim, even the empty alias requires authentication. Preserve stable account/repository IDs when renaming aliases.
5. Every committed-data deletion path, including retention, GC, closure and admin API reset, is delayed by server policy. Proposed default 30 days, administrator range 14–30. No client can shorten it. Temporary never-committed uploads are a separate narrowly defined cleanup class.
6. Distinguish normal retained history from physically recoverable pending data. Pending/held/closure-frozen bytes count toward quota. Full quota never bypasses protection. A recall creates a hold so the next retention scan cannot immediately undo it.
7. Browser recovery must work without the original client or device. Decrypt and generate archives locally. Default read scope; explicit separately scoped recovery-management actions may recall/release, schedule/cancel closure and revoke compromised devices. No upload, immediate purge or policy modification from web roles.
8. Pending closure preserves envelope, history, metadata, chunks and recovery/read access, but blocks new backup writes. Export and closure are separate user decisions. Cancellation remains possible until irreversible purge begins, under the same locking protocol as GC. Cancelling closure does not automatically restore revoked devices.
9. Keep full-server-compromise limits honest: the host can destroy data and can serve malicious web code. No second-copy availability guarantee. Detect corruption, do not promise repair of unique historical data.
10. Implement real end-to-end slices, not success stubs. A file is protected only after server commit acknowledgment. Fault injection must cover SQL/filesystem and recall/purge boundaries.

## Work order

- Extract a MUST checklist, DRAFT choices and GATE decisions; keep explicit traceability to stable acceptance IDs.
- Start with M0 integration spikes: actual-host Ed25519, SQL/private storage/cron, Flatpak folder and keyring grants, background/tray behavior, native/WASM builds.
- Fixed 24-hour retention buckets are still DRAFT. Resolve fixed vs rolling before enabling pruning. A non-destructive prototype may retain everything while the gate is open. Do not block unrelated safe work.
- Before M1/M2, specify canonical signed messages, key/nonce allocation and per-key limits, envelope versions, roles and credential delegation in ADRs. Use known-answer vectors and independent expected outcomes.
- Implement `./scripts/verify --milestone Mx`; required failures/skips or missing dependencies produce nonzero exit. Pin toolchains/dependencies and use lockfiles.
- Finish each milestone with real evidence in `docs/evidence/Mx.md`: commit, versions, commands, results, logs, screenshots and remaining limitations. Do not substitute line coverage for system integration or security reasoning.
- Use fake-clock lifecycle tests and real PHP/SQL concurrency tests before enabling deletion in any deployed prototype. Never point destructive tests at an owner's real backups.
- Keep security/protocol decisions explicit and compatible with the specification. Any weakening needs an explained product decision, not a silent fallback.

## First deliverable

A brief repository/environment audit, ADR and gate register, workspace skeleton, local PHP/SQL development stack, and a working M0 verifier with real integration evidence or clearly identified blockers. Do not publish a release or create production accounts without an instruction to do so.

## Whole-project definition of done

A clean supported Linux machine can install Bakkit through Flatpak, select its server and multiple folders, claim/recover an account, save a generated phrase, and back up unattended in an unlocked user session. All acknowledged versions and protected pending versions restore correctly after losing local state. Quotas reject over-budget writes without sacrificing old data. Retention and delayed collection have tested boundaries, recalls, holds, closure/cancellation and races. A fresh browser can export the complete recoverable account in streamed or bounded batches, then independently schedule and cancel closure without any original device. Notifications/tray states are truthful; updates preserve state; ordinary PHP hosting works. Every MUST has automated tests or explicitly justified real-environment verification. Distribution includes approved branding, AGPL source availability, licenses/SBOM, incident guidance and an accurate threat model.
