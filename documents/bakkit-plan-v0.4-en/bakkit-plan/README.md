# Bakkit — implementation specification package

**Version 0.4 · 3 December 2026 · English edition**

An agent-ready plan for a native Rust Linux backup client, an ordinary-hosting PHP server and a browser recovery/export application. Original application code: **AGPL-3.0-or-later**. Product name and supplied primary icon are approved.

## Start here

1. [AGENT_START.md](AGENT_START.md) — implementation instructions and definition of done.
2. [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) — requirements, threat model, architecture, protocols, lifecycle rules and milestones M0–M9.
3. [ACCEPTANCE_TESTS.md](ACCEPTANCE_TESTS.md) — stable test IDs, exact expected outcomes and evidence requirements.
4. [DESIGN.md](DESIGN.md) — visual tokens, desktop/browser flows, accessibility and branding.
5. [desktop-concept.svg](desktop-concept.svg) — standalone illustrative overview with fictional data and the approved icon.
6. [assets/README.md](assets/README.md) — original icon provenance, dimensions and SHA-256; [approved icon](assets/bakkit-icon-approved.webp).

Pass the complete extracted directory to the implementation agent. This package contains specifications and a visual reference, not application code, executed application tests or a security audit. Production icon exports and the symbolic tray variant remain implementation tasks.

## Decisions incorporated in this revision

- AES-256-GCM and a generated 256-bit recovery secret protect confidentiality even if all server data is copied. Ed25519 remains v1 authentication; no ML-DSA or hybrid requirement.
- Server-configured deletion protection (14–30 days, proposed default 30) applies to committed-data removal, retention, GC and account closure. Recall creates a hold; no immediate client purge.
- Pending/held data consumes quota and remains recoverable with its metadata and key envelopes. Logical retention counts differ from physical retained storage during protection.
- Browser-only recovery works without the original device/app. Local decryption, whole-account export, bounded multi-archive fallback, recall, and separately authorized account closure/cancellation are specified.
- Account closure blocks backup writes, retains recovery access during protection and is cancellable before irreversible purge. Cancellation does not instantly purge overdue history or silently reactivate compromised devices.
- Fully compromised hosting can destroy data or supply malicious browser code; these availability/client-delivery limits are explicit. No claim of complete post-quantum security or guaranteed historical corruption repair.
- All documentation and SVG labels are English. UI localization remains separate, including Czech support and stable English recovery words.

## Remaining decisions

Fixed 24-hour retention buckets and daily thinning are still a DRAFT awaiting confirmation; they are not silently presented as a rolling last-24-hours rule. Other gates include exact runtime/hosting/portal capabilities, publisher app ID, POSIX metadata scope, normative key/nonce/delegation formats and measured browser export limits. Non-destructive prototype work can proceed while these are resolved.

The included icon is unchanged from the owner's chosen attachment. The ZIP is self-contained and contains no credentials, private signing keys, build caches or diagnostic hosting dumps.
