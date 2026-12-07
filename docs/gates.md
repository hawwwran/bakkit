# Gate register

A GATE is a decision or a piece of real-environment evidence that must exist
before the work that depends on it. Safe, unrelated work does not wait for a
gate. Source: plan section 17 and the milestone table in section 15.

| Gate | Question | Blocks | Needs | Status |
|---|---|---|---|---|
| G1 | Retention thinning: fixed 24-hour buckets (DRAFT, tests R01 to R06) or a rolling 24-hour window? | Enabling automatic pruning on any server. The fixed-window policy is implemented and tested ([ADR 0010](adr/0010-history-and-protected-deletion.md), section 2) and off by default (`'retention' => ['enabled' => false]`): until settled a server keeps every version its owner does not ask to remove. | Owner decision | open |
| G2 | Exact hosting limits: SQLite version (3.37 at least, ADR 0015), cron availability and interval, request size and time limits, storage path outside the web root | Supported-version claims, upload chunk limits (M3), P06 | Owner runs `server/tools/hosting-probe.php` on the host and reports the SQLite version and cron options | settled: the probe and the first installation on the owner's host, 2026-12-04 ([M0](evidence/M0.md), [M8](evidence/M8.md)); a cron panel that calls a URL every 15 minutes at most led to the cron address (ADR 0014, section 4a). That host publishes its FTP root, so the base with the storage and the database lies under a published address: only its `.htaccess` that denies everything keeps it private, which `M8-REAL-HOST` step 5 checks there |
| G3 | Supported POSIX metadata: are xattrs and ACLs in scope beyond mode and mtime? | Manifest format details (M1), agent scanning (M5) | Owner decision; default is mode and mtime only | open |
| G4 | Desktop and portal support matrix: do folder grants from the file chooser persist and allow recursive background access; Secret and Background portals; tray hosts | Flatpak as the packaging choice (M5, M6, M8) | Portal spike run on GNOME, Cinnamon and KDE (`M0-PORTAL-*` manual checks) | open |
| G5 | Normative object key derivation, nonce allocation and per-key limits | M1 encryption code | | settled: [ADR 0007](adr/0007-format-v1-keys-nonces-objects.md), with known-answer vectors in `fixtures/format-v1/` |
| G6 | Canonical signed messages, roles and credential delegation format | M2 authentication code | | settled: [ADR 0008](adr/0008-accounts-keys-signed-messages-roles.md), with signed examples in `fixtures/protocol/signed-messages-v1.json` that the client and the server both check |
| G7 | Browser export limits: streaming memory budget and the batch size of the no-install fallback | M7 exit | Measurements in M7 | measured ([docs/evidence/M7.md](evidence/M7.md), "The 5 GiB export"): a 5 GiB export written straight into a file takes 129 MiB above Chrome's baseline against the DRAFT budget of 256 MiB; bounded archives of 256 MiB carried a whole account. Open only for the owner to confirm 256 MiB and 256 MiB as the published limits |
| G8 | Final publisher namespace | Packaging | | settled: `com.hawwwran.bakkit`, [ADR 0004](adr/0004-application-id.md) |
| G9 | Iced accessibility with a real screen reader | M6 UI work; fallback is a native GTK4 GUI through an ADR, never a webview | Screen-reader session with the Iced skeleton (`M0-SCREEN-READER`) and with the M6 window (`M6-SCREEN-READER`). Iced 0.14 exposes no accessibility tree, so the expected answer is that a screen reader finds nothing: the window is fully usable from the keyboard ([ADR 0012](adr/0012-desktop-window.md), section 6) and not with a screen reader | open; the owner decides between shipping version 1 with this limit and a GTK4 window |
| G10 | Actual-host Ed25519 verification (not only function existence) | M2 on real hosting, P06 | `server/tools/hosting-probe.php` on the host (`M0-HOST-PROBE`) | settled: valid signatures accepted, altered ones refused on the owner's host, 2026-12-04 ([M0](evidence/M0.md)) |
| G11 | Public source location for the AGPL corresponding-source links in desktop and web | M9 distribution; link text in M6 and M7 | Owner names the repository URL | settled: the owner had the repository published at https://github.com/hawwwran/bakkit on 2026-12-04. About in the window's Settings shows the address, and the footer of the recovery page links it, in a new tab without a referrer |

Settled choices that are not gates: product name Bakkit, the approved icon,
AES-256-GCM, Ed25519, license AGPL-3.0-or-later.

The default deletion-protection delay is 30 days within the confirmed 14 to 30
day range; the server already rejects configuration outside that range.
