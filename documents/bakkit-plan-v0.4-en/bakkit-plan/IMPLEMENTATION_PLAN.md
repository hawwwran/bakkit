# Bakkit — implementation plan

Version 0.4 • 3 December 2026 • English implementation specification

Product: **Bakkit**. Technical name: `bakkit`. License for original application code: **AGPL-3.0-or-later**. Approved icon: `assets/bakkit-icon-approved.webp`.

## 0. How to use this specification

This package specifies a future application. It is not evidence that the application exists, that its tests pass, or that its cryptography has been audited. Read AGENT_START.md, this document, ACCEPTANCE_TESTS.md and DESIGN.md. The SVG is an illustrative UI concept with fictional data.

Implement in milestones. Each milestone requires reproducible acceptance evidence. A screenshot, stub, mock server or successful compilation does not establish working backup or recovery. Record security/protocol decisions in architecture decision records (ADRs). Use maintained cryptographic libraries; do not implement cryptographic primitives yourself.

- **MUST**: confirmed product requirement or required safety invariant.
- **DRAFT**: proposed implementation choice, adjustable through an ADR without weakening requirements.
- **GATE**: unresolved decision that must be settled before dependent work or release.

This revision supersedes v0.3. It adopts AES-256-GCM for confidentiality and Ed25519 for authentication, introduces cancellable delayed deletion including retention and account closure, and extends the web reader into a recovery and account-exit application. ML-DSA, hybrid signatures and shared-secret authentication are NOT v1 requirements.

## 1. Product and deployment scope

MUST: a full local Linux application written in Rust, without Tauri, Electron or a desktop webview. Watch and back up multiple user-selected folders to a configurable PHP server URL, preserving recoverable versions and deduplicating before encryption. Never send plaintext file contents or names to the server.

The server includes a browser recovery application. It supports browsing, history, file/version downloads, multi-file/folder ZIP export, complete export, recalling pending deletions, scheduling account closure and cancelling it. It does not upload backup data or manage watched folders. It must work after every original client and device has been lost, with only the server address, account identifier and recovery phrase.

Production: ordinary shared PHP 8.x hosting, without root, Docker, a Rust daemon or long-running workers. Short cron tasks are allowed. Development/CI uses a local containerized PHP server and SQL database. Pin exact supported versions in M0.

Observed hosting probe, supplied by the owner on 3 December 2026: PHP 8.5.13, FPM/FastCGI, OpenSSL 1.1.1w-freebsd, Sodium extension present and Ed25519 verification function available. ML-DSA-65 public-key import failed with unsupported-algorithm errors. This is capability evidence, not an audit or proof that all needed features work. Recheck real Ed25519 verification, storage permissions, SQL, cron, limits and all functions actually used. Do not require OpenSSL 3.5 for v1. The server never needs to decrypt backup content; browser and native clients do that.

MUST: AGPL-3.0-or-later, LICENSE, SPDX identifiers, THIRD_PARTY_NOTICES, dependency/asset license review, SBOM, and corresponding-source links in desktop and web. Commercial use is permitted under the license terms.

Out of v1: two-way sync, edit merging, Windows/macOS releases, mobile clients, parity or a second backup replica, guaranteed historical bitrot repair, arbitrary public account creation, and fully post-quantum authentication/TLS. Keep platform services abstract for future operating systems.

## 2. Security model and guarantees

### 2.1 Confidentiality is the primary guarantee

Assume an attacker can download the complete database, ciphertext objects and recovery envelope, and archive them indefinitely. Confidentiality must not depend on download authorization, an obscure account alias or transport encryption alone. Access controls remain enabled for abuse prevention and account integrity; the threat assumption does not mean making all blobs publicly accessible.

MUST: use client-generated random 256-bit secrets and AES-256-GCM for content and recovery protection. No plaintext data key or recovery phrase is ever sent to the server. Do not wrap those secrets using RSA or classical elliptic-curve key exchange as their sole protection. Capturing and later decrypting TLS should expose application ciphertext, not the content keys.

The intended claim is: **long-term backup confidentiality designed to resist known classical and quantum attacks**, subject to correct implementation and secure client keys. Do not claim absolute impossibility of decryption or that the whole application is post-quantum. Argon2id is a key derivation function, not the source of a special PQ guarantee. Ed25519 is not post-quantum. Future cryptanalytic advances cannot be ruled out. Algorithm migration cannot protect ciphertext already copied by an attacker.

### 2.2 Availability and integrity have separate limits

The server is untrusted for confidentiality but relied on for availability. An attacker controlling its filesystem/admin environment can erase data, bypass application deletion delays or deny service. This is accepted; no second-copy availability guarantee is promised.

The deletion delay protects against compromised client credentials and API misuse while the server enforces policy. It is not immutable storage against a malicious host administrator. AEAD detects corrupted/forged ciphertext but cannot force the server to supply all objects. Authenticated history is not proof of freshness: a server can replay older valid objects. Local last-seen checkpoints detect some rollback; a fresh recovery client without an external checkpoint cannot prove completeness or freshness.

A compromised client can read its own secrets and submit harmful new versions. Protect existing objects through immutability, server retention floors and delayed collection. A compromised web-delivery server can replace JavaScript/WASM and steal a phrase when entered. Browser recovery requires trusting the delivered client. A separately distributed trusted desktop client provides stronger isolation. WASM, CSP and HTTPS do not eliminate malicious-server delivery risk.

Operational metadata may reveal activity, object sizes, timestamps, version counts and opaque relationships. Encrypt names and paths, but do not claim zero metadata leakage.

## 3. Architecture

DRAFT workspace:

| Component | Responsibility |
|---|---|
| `crates/core` | Object format, chunking, deduplication, encryption, manifests and restore; no GUI/watch/HTTP dependencies |
| `crates/protocol` | Versioned API types and canonical signed messages |
| `crates/agent` | Filesystem, encrypted bounded spool, SQLite durable queue, scheduler, HTTP and crash recovery |
| `crates/desktop` | Iced UI; no duplicate retention or crypto implementation |
| `crates/platform-linux` | Portals, keyring, StatusNotifier tray and notifications |
| `crates/cli` | Test and emergency backup/restore using the same core |
| `crates/wasm` | Narrow browser recovery and lifecycle authorization bindings |
| `server` | PHP API, PDO, MySQL/MariaDB InnoDB, migrations and bounded cron jobs |
| `web` | TypeScript UI, Worker and WASM; decryption and ZIP creation stay in browser |
| Supporting directories | `tests`, `fixtures`, `packaging/flatpak`, `docs/adr`, `docs/evidence` |

DRAFT GUI: Iced, Linux tray through a maintained StatusNotifier implementation such as ksni. Iced draws compiled widgets; it is not GTK and not a webview. Abstract future platform integrations behind PlatformServices.

Core builds for native Linux and wasm32. Inject time/random sources only in tests; production uses OS/browser CSPRNG. No desktop dependencies in the WASM dependency graph.

## 4. Accounts, authentication and authorization

### 4.1 Stable identities and aliases

Separate public alias, immutable account_id, repository_id and account epoch. Aliases such as `karel` are identifiers, not passwords. Renaming does not change object binding, keys or repository identity.

With no explicitly configured accounts, initialize exactly one implicit account with an empty alias and stable ID. After it is claimed, the empty alias still requires authentication. Later an administrator may map `moje` to this SAME account ID and create a distinct `karel` account. Config errors after initialization must fail closed, never reopen registration or recreate an implicit owner.

Config defines permitted accounts, quotas, aliases, claim permissions and policy. SQL holds actual claims, keys, epochs and lifecycle state. Provide a validated admin tool and a safe deployment/migration method for hosts without shell access; never expose an unauthenticated admin endpoint.

### 4.2 First claim

MUST: first claim of a pre-authorized unclaimed account has no invite token or user password. A claimant supplies public keys, proof of possession, repository identity and an encrypted recovery envelope. Rate-limit and bound requests. Unknown aliases cannot create accounts.

Claim is atomic with a unique account constraint: exactly one concurrent claimant wins. Persist client secrets safely before claiming. Idempotent retries must not create partial accounts. The owner accepts the risk that someone else claims a vacant account first; an administrator may reset the claim and let the intended user retry.

Admin claim reset revokes sessions/keys, increases epoch and creates a new repository identity. Never expose the previous owner's objects or envelope to the new claimant. Old data enters protected quarantine, still charged until actually collected. Admin API tools follow delayed-deletion policy; direct filesystem destruction by the host is outside the guarantee. Retired repositories require an explicit old-owner recovery path or admin-assisted reversal during quarantine, not access through the new claimant's alias.

### 4.3 Ed25519 and scoped sessions

MUST v1: Ed25519 via maintained libraries, PHP verification through ext-sodium. No custom ML-DSA implementation, hybrid or HMAC authentication redesign is required.

Sign a single-use server challenge binding protocol/domain prefix, account/repository, epoch, server audience, expiry, challenge ID, requested scope and key ID. Define exact canonical byte encoding; do not concatenate ambiguous JSON strings. Atomically consume successful challenges, issue short-lived random bearer tokens and store only token hashes. Production HTTPS is mandatory; explicit loopback development mode may allow HTTP.

Capabilities are server-enforced, not UI-only. DRAFT roles:

| Credential | Permitted capabilities |
|---|---|
| Per-device key | Read and backup writes; no direct physical deletion, account closure or policy changes |
| Browser read key | Catalog/history/object reads and export, including recoverable pending versions |
| Recovery-management key | Recall/hold/release, schedule/cancel account closure, and explicitly confirmed device revocation/enrollment; no backup uploads through this role |

The encrypted recovery envelope contains the recovery-management secret and browser read secret. Desktop device secrets are separate and revocable. The full recovery phrase is an owner capability; keeping the default browser session read-only does NOT isolate management secrets from someone who possesses the phrase or controls the browser code.

Default web browsing uses only a read-scoped session. Obtain a fresh management challenge for lifecycle actions after explicit UI confirmation. Bind the exact operation, target IDs, generation and policy acknowledgment into its signed authorization. Reject reuse, scope escalation and stale state. Management operations cannot alter server policy or request immediate purge.

Revocation invalidates sessions and pending authorizations. Read/recall/closure-cancellation remain available to a valid recovery identity when the account is pending closure. Enrollment, uploads and ordinary device sessions are blocked then. Cancelling closure does not automatically re-enable potentially stolen device credentials. Design the precise delegation format in an ADR before M2.

## 5. Recovery keys and unattended operation

MUST: generate 256 bits of real random entropy using CSPRNG, represented with a checked bundled word list and checksum. Never accept a human-created password as equivalent protection of the public recovery envelope.

DRAFT: BIP-39 mnemonic encoding, 24 English words from the standard 2048-word list, 256 entropy bits plus 8 checksum bits. Use only mnemonic encoding/decoding and published vectors, not wallet seed derivation or implicit BIP-39 PBKDF2. Specify normalization; pin word-list version/hash and review licensing. Recovery words stay English independently of UI locale. No runtime word-list download.

Envelope: independent random content, deduplication and recovery/read authentication secrets, protected with AES-256-GCM using a key derived from the decoded 32-byte entropy by Argon2id. Include random salt, nonce, format version and authenticated KDF parameters. Validate upper bounds before allocation. DRAFT Argon2id profile: 64 MiB, t=3, p=1, 32-byte output; benchmark native and WASM in M1, never silently weaken parameters.

The envelope is retrievable before login to avoid circular recovery. Bound size and rate; bind it to account/repository/epoch and verify structure after decryption. Retain all envelopes/format dependencies needed for protected historical data and pending closure. Never leave a protected object encrypted under a key whose only recovery envelope has already been collected.

Secrets never enter URLs, logs, telemetry, crash reports, analytics or shell arguments. Explicit phrase reveal, offline save/print and random-word confirmation. Clipboard only on explicit action, with best-effort clearing. Checksum is not authentication.

Unattended operation after setup: Secret portal -> per-app secret -> authenticated encrypted local key storage. An unlocked system keyring permits startup without typing the phrase. Locked/missing keyring means LOCKED, never plaintext fallback. Run in the logged-in user session; pre-login backup is not v1. Limit file permissions and make best-effort memory erasure without claiming protection from a compromised OS.

Changing the phrase rewraps the same data keys. A copied old envelope plus the old phrase still reveals those keys. Compromise rotation is a separate explicit operation, not a fictional password reset that revokes old ciphertext access. Replacing/retiring envelopes follows the recoverability and deletion rules.

## 6. Encrypted objects, deduplication and immutability

DRAFT: content-defined chunking using a maintained implementation, minimum 256 KiB / average 1 MiB / maximum 4 MiB. Parameters are repository-format properties. Small files produce one chunk. Encrypted KeePass/KDBX or compressed files may change almost entirely; never promise delta savings for them.

Chunk ID = HMAC-SHA-256 of domain-separated plaintext under a client-only repository deduplication key. No cross-account deduplication. Reuse an existing verified immutable object for an existing ID. Compress new chunks only with bounded expansion, then encrypt. Manifests use random unique IDs.

MUST AES-256-GCM with a full 128-bit tag. Define normative key derivation, nonce allocation and per-key usage limits in M1. DRAFT: domain-separated per-object keys derived with HKDF from a client-only master, including repository, type and object ID. The same key/nonce must never encrypt different input, including re-encryption, concurrent writers, repairs, rewraps and crash retries. A retry should reuse prepared ciphertext. Do not rely on an unbounded global random-nonce stream under one long-lived key.

AAD binds format, repository/account, object type, object ID and declared lengths. Validate AEAD, decoded lengths, chunk IDs/order and whole-file digest. Do not expose unauthenticated plaintext as successful output. Restore to a temporary file and publish only after verification.

Encrypted manifests contain names, relative paths, file/root IDs, type, attributes and chunk ordering. The server has an opaque reference graph for retention, quota and collection. Signed commits and encrypted manifests must bind the same reference set; clients verify consistency on restore. Cross-account, missing or purging-object references are rejected.

Objects are immutable. Never allow overwrite of old ciphertext, manifest or required catalog with a new upload under the same ID. Local edits and renames create versioned records. Repair of corruption, if implemented, is a separate audited protocol that preserves needed old state and cannot bypass deletion policy.

## 7. Logical history retention

The owner wants a burst of 100 changes in 24 hours to leave the preceding checkpoint and the latest ten changes in normal history, while preserving older recovery points around a 30-day horizon. Exact daily thinning remains a GATE; it was not explicitly approved. The following deterministic rule remains DRAFT.

Parameters: N=10, W=24 hours, D=30 days. Repository epoch E is immutable. bucket(t)=floor((server_received_at-E)/W). Server commit_seq breaks equal timestamps. Client clocks and file mtimes do not determine retention.

For each file independently, the normal retained set is the union of:

1. The latest N distinct committed versions in the current bucket.
2. The latest version in each closed bucket within the D horizon.
3. The latest version with received_at <= now-D, if present (the anchor).
4. The current live version even if older.

Empty days create nothing. Deduplicate IDs. Protected old points take precedence over a global count of ten. Typical maximum is daily points plus ten recent versions plus an anchor, not ten total. Buckets crossing midnight can produce a different set than a rolling 24-hour window. Confirm the choice before enabling automatic retention decisions; until then the prototype may preserve everything.

Compute policy server-side using opaque IDs. New file IDs, forged clocks, an upload flood or changed client settings must not erase old identities or shorten server protection. Removing a watched folder stops backup and never schedules removal by itself.

An explicit committed tombstone denotes source deletion. A missing mount or failed read does not. DRAFT: keep the last content normally retained until at least D after its tombstone; only then may it become a collection candidate. Historical points retain their own requirements. Catalogs and tombstones remain as long as needed for any retained or pending version.

**Logical pruning is not physical deletion.** Every previously committed version excluded by policy enters the deletion-protection lifecycle below. Example: normal history can show 11 versions after a burst, but the other committed versions remain recoverable in Pending deletion until their deadlines. This increases storage beyond the old v0.3 model. Deduplication reduces physical cost but cannot guarantee small growth, especially for KDBX. Do not claim only ten physical versions exist during the protection period.

A current tree and retained individual versions are supported. Selecting the nearest file versions is not a guaranteed atomic historical snapshot of an entire folder.

## 8. Delayed deletion, recall and account closure

### 8.1 Server policy and protected data

MUST: no client-facing operation immediately destroys committed recoverable data. This includes explicit removal, automated retention, garbage collection, account closure, admin API reset and destructive envelope retirement. Protection is enforced by server configuration and server time.

DRAFT default: deletion_protection_days=30, configurable by the administrator from 14 through 30 days. Keep this distinct from history horizon D. Store the applicable delay and server eligible_at when scheduling; a later reduction never shortens an already established deadline. A policy increase can extend deadlines. Clients cannot change policy, backdate requests or submit authoritative deadlines.

Protection covers the complete recoverable graph: content chunks, manifests, tree/catalog records, required envelope/key versions and account access information. Physical quota includes all protected bytes. A full account cannot accelerate cleanup. Reserve operational space so recall/cancellation and reads still work when backup quota is full.

Uncommitted staging uploads, expired reservations and incomplete temporary data that were NEVER referenced by a successful commit may use a shorter bounded cleanup TTL. This exception must not include lost-reference committed data; reconciliation must establish provenance before cleanup.

### 8.2 Version lifecycle

DRAFT states: RETAINED -> PENDING_COLLECTION -> PURGING -> COLLECTED. A recall moves PENDING_COLLECTION to HELD. A held version remains recoverable and is excluded from automatic pruning until the owner explicitly releases the hold; release starts a fresh full protection delay unless normal retention already requires keeping it. Do not immediately requeue recalled versions in the next retention scan.

Schedule: persist deletion generation, reason, requested_at, policy snapshot, eligible_at and protected reference set atomically. Repeated schedule requests for the same generation are idempotent and cannot shorten the delay. Pending versions remain discoverable/downloadable with reason, countdown and a recall action. A new retained reference protects a shared chunk and can restore normal retention for a version.

Recall: authenticated recovery-management action, valid until the purge transition. Before any mutation, apply the server-time and generation checks under the same lock used by GC. Stale jobs cannot purge a recalled or requeued generation. An eligible item remains cancellable until a collector atomically changes it to PURGING; after that, return TOO_LATE clearly. Never promise cancellation once physical deletion has begun. Locks/leases protect concurrent exports; read leases are bounded and renewable with resource limits.

Sweep: short leased cron batches; recheck all deadlines, references, holds and leases at the destructive boundary. A chunk is collectable only when every protecting dependency is released and no protected operation references it. No naive refcount-only decision; include reconciliation. Crash recovery resumes safe PURGING work and never removes a retained/pending/held dependency.

### 8.3 Account closure

The web can explicitly schedule account closure without any desktop client. Export is offered first but is separate and not mandatory. Completing a download does not prove that the user stored or verified it.

Lifecycle: ACTIVE -> CLOSURE_PENDING -> PURGING -> CLOSED. Scheduling closure creates one immutable closure generation and deadline from server policy, disables new backup commits/device enrollment, revokes ordinary device sessions and cancels uncommitted uploads. Preserve recovery/read access, envelope, metadata and EVERY still-existing committed version/object, including already-pending versions, until at least the closure deadline and any later existing protected deadline. Freeze ordinary retention/GC for this protected account graph during the wait.

Closure must coordinate with uploads and collectors: commits ordered before closure are protected; later commits are rejected. A collector that already irreversibly began deleting an item cannot be undone. Closure UI must not claim recovery of already-collected data.

At closure expiry, authorize irreversible purge only after all applicable protection deadlines and bounded export leases permit it. Account closure is an explicit account-wide intent: ordinary retention/holds do not retain the account forever after the closure grace expires. Warn that closure includes held versions. No client command bypasses the waiting period.

Cancellation before PURGING restores ACTIVE, clears closure intent and preserves the frozen graph. Versions that were normally retained before closure resume normal retention. Versions kept only by the closure freeze get a fresh full delay if pruning is now appropriate; previously held versions remain held. Never purge overdue pre-closure candidates immediately on cancellation. Device credentials stay revoked; explicitly reauthorize trusted devices afterward.

Repeated closure requests do not shorten deadlines. Recall while closure is pending cannot silently override account closure: offer Cancel account closure first. After cancellation the user can recall individual versions. During CLOSURE_PENDING, ordinary device uploads fail even with previously issued tokens.

After irreversible purge, remove account secrets/envelope/catalog and physical data, updating capacity after actual removal. Retain only minimal non-secret closed-ID/generation audit markers needed to prevent replay and accidental auto-recreation. Do not automatically reopen the alias for claim; admin action is required.

### 8.4 User-visible protection and incidents

Display queued deletions, exact earliest deletion times, reasons and recall/closure cancellation. Notify on destructive intent and status changes; aggregate retention notices to avoid per-version spam, but make explicit removal and account closure prominent. Desktop shows a persistent badge/banner; web shows the same server state. No email sender is required unless explicitly configured later. Offline users cannot receive guaranteed alerts; the protection window is finite.

If credentials were stolen, recalling data alone is insufficient: revoke the compromised devices/sessions using recovery authority. Compromise of the recovery-management identity itself cannot be solved solely by UI confirmation. Document administrative account lock/recovery procedures and the distinction from full server compromise.

## 9. Storage, quotas and transactions

MUST: per-account quota and global cap, counting physical ciphertext, retained/pending/held data, metadata, temporary files and active reservations without double counting. Maintain an independent operational reserve for SQL, logs and lifecycle controls. Other hosted applications can still fill disk externally; a low-disk watermark stops intake.

Upload lifecycle:

1. Plan bounded object IDs/lengths and reference lists.
2. Reserve capacity transactionally under account/global row locks in a consistent order. Concurrent duplicate uploads have one reservation or a conservative documented scheme, never underestimated capacity.
3. Stream bounded objects to private staging, outside the webroot. Enforce actual length/body limits; verify ciphertext hash before publication. Transfer chunks, not whole multi-gigabyte files in a single request.
4. Idempotently commit only when all referenced objects exist and are verified; atomically publish manifest references and catalog entries. An acknowledged commit remains recoverable after crashes.
5. Compute retention and schedule candidates; never pre-delete protected history to make an upload fit.

Quota rejection returns QUOTA_EXCEEDED, required_bytes and available_bytes before accepting unreserved data. Existing recovery remains available. Pending deletion is not free capacity. UI separates retained, pending, held and reserved bytes; deduplicated categories must use a documented non-overlapping accounting convention. Extra headroom may be required even if a future cleanup will reclaim old chunks.

SQL and filesystem do not share an ACID transaction. Implement staged/published/purging state and a reconciler, with fault injection between each step. Release capacity only after actual byte removal. Expired reservation cleanup is idempotent. Garbage collection follows section 8 and runs independently of new uploads.

## 10. Desktop and filesystem behavior

Settings include target HTTPS URL (including subdirectory), alias, multiple roots, exclusions, rescan interval, bandwidth cap, cache budget, autostart and notifications. Show server retention/deletion policy as read-only. Validate capabilities and repository identity before connecting. Never forward sessions or secrets automatically to another origin; cross-origin redirects require explicit reconnection.

Watcher + debounce + periodic rescan and durable SQLite queue. Exclude own cache, sockets and special files. DRAFT symlinks are stored as metadata without following external targets. Initial scope: ordinary files/folders, best-effort POSIX mode/mtime; xattrs/ACL are a M0 scope gate. Reject overlapping roots with a clear explanation. Separate IDs for roots sharing a basename.

Compare identity, length and mtime before/after reads; retry changes. This does not guarantee transactional consistency of open application databases. Recover from watcher overflow, sleep, restart and disconnection through rescan. Missing mounts/permissions never become mass tombstones. Rename detection is best effort; uncertainty must not destroy old history.

Keep the local spool encrypted and bounded. Offline capacity limits can lose intermediate versions: surface that explicitly. Coalescing not-yet-committed changes is allowed under documented capture policy; never describe uncommitted intermediate changes as recoverable server versions. Files are protected only after commit ACK.

States: INITIAL_SETUP, LOCKED, IDLE_PROTECTED, SCANNING, UPLOADING, OFFLINE, PAUSED, QUOTA_BLOCKED, ACCESS_REVOKED, CORRUPTION_DETECTED, CLOSURE_PENDING and ERROR. Pending version deletion is an orthogonal persistent condition, not always a fatal backup failure. High-priority errors cannot be overwritten by cosmetic success. Deduplicate notifications and retain actionable issue history. Closing the window continues background backup; explicit Quit stops; relaunch activates one instance.

Restore defaults to a new destination; overwrite is explicit. Prevent traversal, absolute paths, NUL, symlink escape and zip-slip. Do not publish a partially verified restored file as complete.

## 11. Browser recovery and exit

MUST: recovery from a fresh browser without original device, local database or app installation. Provide URL/alias/phrase -> public envelope -> local decryption -> scoped authentication -> tree/history/export. No secrets in URL, localStorage or sessionStorage. Default memory-only keys and inactivity lock with best-effort erasure. No third-party analytics/scripts/CDN fonts; self-host bundle and WASM. Use a restrictive CSP compatible with the tested WASM build.

Browse roots, search decrypted metadata locally, show retained and pending histories, preview bounded text/raster images, download individual versions, selected files/folders, all current files, or all still-recoverable versions including pending/held data. History export is an explicit option, default off. Include a safe index of root/file/version IDs and timestamps. Do not execute HTML/SVG or scripts; escape names.

Decrypt and generate ZIP in a Worker using shared Rust/WASM core. Support ZIP64 and incremental processing. Test streaming to File System Access API where available. For browsers without suitable output streaming, offer bounded independent ZIP archives with an index and resumable export selections; this is not a multipart split ZIP. A user must be able to export the account through multiple manageable downloads without installing the desktop app. A compatible streaming browser or desktop is an optional faster alternative, not the only recovery escape route. Disclose size limits before downloading; never load the whole account into RAM.

Exports acquire bounded renewable read leases; account remains subject to resource and deadline policy. Cancellation stops network/worker work and marks partial outputs. Show verified data/export completion separately from proof of durable local storage.

Default session is read-only. Explicit recovery-management actions are the only mutation exception: recall/release holds, schedule/cancel closure, and revoke compromised devices where exposed. These cannot upload/overwrite backup data, change quotas/policy or purge immediately. Backend tests must cover the permission matrix, not just hidden buttons.

Closing the account is an explicit separate flow with export guidance, exact earliest deletion time, confirmation and persistent cancellation access. Recovery keys/envelope are retained throughout the protection period. Do not require a missing original device to cancel closure.

## 12. Hosting, API and configuration

Maintain a versioned OpenAPI contract. Groups: capabilities; account lookup/claim; public recovery envelope; challenge/session; upload plan/reserve/object/commit/abort; catalog/version/object reads; integrity status; device authorization/revocation; pending deletions/recall/hold release; account closure status/schedule/cancel. Admin reset is not an ordinary backup route. No immediate purge route is exposed to clients.

Version API and repository format separately. Unknown versions fail clearly. Cursor pagination, bounded parsing/batches/objects, timeouts, rate limits and safe content types are required. No-store for challenges, sessions, lifecycle status and recovery responses where caching would expose stale epochs/state. Derive storage paths only from validated internal IDs. Public storage URLs must be inaccessible.

Illustrative configuration (runtime may use PHP or JSON instead of YAML):

```yaml
server_id: persistent-random-id
storage_dir: /private/bakkit-data
global_storage_limit_bytes: 107374182400
operational_reserve_bytes: 2147483648
deletion_protection_days: 30
history:
  recent_versions: 10
  window_hours: 24
  horizon_days: 30
accounts:
  - id: existing-owner-id
    alias: moje
    quota_bytes: 53687091200
    claim: existing
  - id: new-karel-id
    alias: karel
    quota_bytes: 21474836480
    claim: open
```

Generate actual stable IDs during installation. `existing` never authorizes arbitrary key replacement. Validate policy bounds and prohibit config reload from shortening recorded deletion deadlines. Use UTC server timestamps and detect suspicious clock jumps; suspend destructive GC until reconciled rather than trusting client clocks or jumping prematurely into expiry.

Development: Docker Compose with PHP-FPM, nginx/Apache, MariaDB and a cron runner, persistent test volumes and pinned targets. Include an old-OpenSSL-compatible CI profile plus real-host smoke tests; local Docker success is not hosting evidence. Production ZIP includes Composer vendor and built web assets, requiring no npm/composer/root on hosting. Installer checks Sodium, PDO driver and any actually required extensions. Support subdirectory deployment.

Private storage outside webroot is a release requirement. Verify direct URL fetch cannot bypass auth. Keep cron jobs bounded by time/bytes and protect administrative tools. Publish supported versions honestly; security maintenance of hosting dependencies remains a separate operational responsibility.

## 13. Corruption detection

Detect corruption with ciphertext checksums and authenticated client verification. A bounded periodic server scrub can flag accidental bitrot without plaintext. Persist scrub progress and report affected versions and dependencies, including manifests and catalogs. This is detection only, not a promise of repairing historical data without a second copy.

Optional repair from identical local plaintext requires a separate controlled, audited workflow preserving immutable-history guarantees. Full quota cannot block reads, diagnostics or recovery. Checksums are not protection against a malicious server that can rewrite checksums too.

## 14. Distribution and updates

MUST Linux first, Debian/Ubuntu target; test GNOME, Cinnamon and KDE. DRAFT distribution: Flatpak with signed repository and stable/beta channels, preferably a reviewed distribution channel when ready. Final app ID must derive from a namespace controlled by the publisher. Do not invent domain ownership.

Use persistent folder grants, Secret/Background/Notification portals and least privilege. Verify directory grants actually support recursive/background watch access on supported portal implementations. Do not silently widen sandbox permissions. If a necessary portal workflow cannot support the requirements, record a release-blocking gate and a concrete packaging alternative.

Tray support differs by desktop. Provide launcher/window/notification fallback when no tray host exists. Never silently install GNOME extensions. Explain background behavior and expose explicit Quit.

Updates are delivered by Flatpak tooling and desktop software management; the application may show version availability/release notes and direct users to that update flow. Do not promise unattended updates where the platform does not provide them. Never overwrite `/app` or run downloaded binaries as an application updater. Pin dependencies, verify release provenance and preserve keys, grants, roots, spool and schema through upgrades. Make migrations transactional/recoverable and test interruption. GitHub tags can inform availability but are not an installation trust mechanism.

## 15. Milestones and exit gates

Every stage includes executable tests using the IDs in ACCEPTANCE_TESTS.md. Later stages rerun applicable earlier suites. Manual environment evidence is additional, never a substitute for backend tests.

| Milestone | Expected delivered state | Exit evidence |
|---|---|---|
| M0 — Contract and integration spikes | Workspace, license, locks, ADR register, OpenAPI draft, local PHP/SQL stack, CI scaffold; minimal real Flatpak portal/tray prototype | Native/GUI/WASM skeleton builds; PHP/DB health; persistent folder grant and secret/background/tray behavior on real desktops; actual-host Ed25519 check; pin toolchains and settle fixed vs rolling retention before pruning |
| M1 — Format and crypto | Normative format-v1, canonical encoding, mnemonic/envelope/chunk/manifest/restore core | C01–C12, published vectors, native-WASM parity, empty/small/large roundtrips, no plaintext canaries, bounded KDF/decompression, nonce/concurrency properties and parser fuzzing; measured recovery resources |
| M2 — Accounts and roles | SQL migrations, atomic claim, aliases, public envelope, real Sodium auth, read/device/recovery role matrix | A01–A14; 20-way claim race, replay/audience/epoch/scope rejection, rename identity preservation, recovery-only authorization and reset isolation |
| M3 — Transactional backup and restore | Real Rust CLI -> PHP -> SQL/storage -> clean-client recovery, quotas and reconciler | Q01–Q12, C08; dedup and KDBX behavior, reservation races, fault injection at each publish boundary, no overwrite, actual restoration without local SQLite |
| M4 — History and protected deletion | Server retention, tombstones, pending/held lifecycle, recall, closure/cancel and bounded GC | R01–R12 and D01–D18 with exact sets, fake clock and recoverability; 60-day churn simulation, cancellation/purge races, no early deletion, closure freeze and quota accounting |
| M5 — Background agent | Multiple roots, watch/rescan, durable queue, bounded encrypted spool and unattended keyring | F01–F10 and C10; restart/offline/sleep/overflow/mount-loss tests, no spurious deletions; closure stops writes; honest missing-intermediate-version reporting |
| M6 — Desktop UX | Complete Iced onboarding/overview/folders/restore/activity/settings, tray, pending deletion/recall and closure status | UI flow without CLI, screenshots of states, keyboard/dark/light/200% scale, B01–B03, P02–P03, persistent actionable problems and explicit Quit behavior |
| M7 — Browser recovery and account exit | Local WASM decryption, browsing/history, streaming and bounded multi-archive export, lifecycle controls | W01–W12 against real PHP; recover without app/device; export byte parity; all management permission checks; 5 GiB streaming export with DRAFT working-memory target <256 MiB above browser baseline, including worker/WASM; fallback whole-account export in batches |
| M8 — Distribution and actual hosting | Signed Flatpak channels, production PHP ZIP, upgrade/deployment/runbook documentation | P01–P07; clean install/update preserve state; real shared-host claim/backup/restore/cron and delayed-deletion smoke, no root/daemon or public blob paths |
| M9 — Release candidate | Requirement/test matrix, evidence, SBOM/notices, threat model, sources and release artifacts | All required tests pass; no unresolved critical findings; empty-device and browser-only recovery; corruption, recall, closure, revocation drills; concurrency stress and 24-hour bounded-resource soak; manual results separately recorded |

## 16. Verification contract

Implement `./scripts/verify --milestone Mx` as the local entrypoint (it does not exist in this planning package). It provisions an isolated stack, applies fixtures, executes relevant suites and cleans up resources. Missing prerequisites or skipped required tests cause nonzero exit; never report success because Docker or a browser was unavailable.

Each `docs/evidence/Mx.md` records commit SHA, date, exact runtimes/toolchains, commands, exit codes, passed/failed/skipped counts, logs/JUnit/coverage/screenshots and remaining gates. Maintain test-ID traceability and independent expected outcomes. Tests use synthetic public fixtures, never real owner secrets.

Coverage targets: at least 90% branch coverage for critical policy, parsing, authorization and quota logic; at least 80% line coverage for other application logic. Explicit invariant tests cover remaining critical paths. Missing targets block the gate or require an explicitly justified revision, not silent omission. Coverage is not cryptographic assurance. Real portals, accessibility and desktop integration need manual/session tests in addition to automation.

## 17. Remaining gates and primary references

Open gates: fixed vs rolling retention/thinning; exact hosting limits/cron/SQL versions; supported POSIX metadata; desktop/portal support matrix; normative key delegation and object nonce scheme; browser export limits; final publisher namespace. Default deletion delay is proposed as 30 days within the confirmed 14–30-day requirement. These must not be confused with settled choices of product name, icon, AES-256-GCM or Ed25519.

Useful primary references (verify implementation versions in M0):

- Iced: https://github.com/iced-rs/iced
- Flatpak sandbox: https://docs.flatpak.org/en/latest/sandbox-permissions.html
- Desktop integration: https://docs.flatpak.org/en/latest/desktop-integration.html
- Secret portal: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Secret.html
- Background portal: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Background.html
- BIP-39: https://github.com/bitcoin/bips/blob/master/bip-0039.mediawiki
- Argon2: https://www.rfc-editor.org/rfc/rfc9106.html
- GCM: https://csrc.nist.gov/pubs/sp/800/38/d/final
- NIST PQ/AES FAQ: https://csrc.nist.gov/projects/post-quantum-cryptography/faqs
- PHP Ed25519: https://www.php.net/manual/en/function.sodium-crypto-sign-verify-detached.php
- Browser output: https://developer.mozilla.org/en-US/docs/Web/API/Window/showSaveFilePicker
- License: https://www.gnu.org/licenses/agpl-3.0.html
