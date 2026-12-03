# Bakkit — design and UX specification

Version 0.4 • 3 December 2026

A modern, approachable native desktop application and a matching browser recovery application. This document and desktop-concept.svg describe intended UI, not implemented screens. The concept uses fictional data.

## Design principles

A calm personal tool whose status is supported by concrete facts. Within five seconds the user should understand what is backed up, when the last successful commit happened, what blocks progress and how to recover files. Keep chunk IDs, nonces and protocol terms in diagnostics. Avoid decorative charts, terminal panels, glass effects, large gradients or heavy shadows. Use status text plus an icon, not color alone.

The planning documents and concept labels are English. Keep UI strings localizable; retain the earlier Czech UI requirement, with English resources available for implementation/testing. Recovery words always use the pinned English word list. Do not mix locales within a screen or translate recovery words.

## Design tokens

| Token | Light | Dark | Purpose |
|---|---|---|---|
| background | #F5F7F9 | #111820 | Window |
| surface | #FFFFFF | #19232D | Cards/lists |
| surface_subtle | #EDF2F5 | #21303C | Hover/selection |
| text | #172B3A | #EEF4F8 | Primary text |
| text_secondary | #526574 | #B2C1CC | Supporting text |
| border | #D8E1E7 | #3C4C59 | Separators |
| accent | #146F78 | #76D2D1 | Main actions/focus |
| on_accent | #FFFFFF | #10232B | Accent button text |
| success | #246B46 | #91D4A8 | Success |
| warning | #865500 | #F0CC7A | Attention |
| danger | #B33232 | #FFACAC | Errors/destructive intent |

Measure real combinations: normal text >=4.5:1, large text >=3:1, meaningful focus/icon boundaries >=3:1. Secondary text is not disabled text. Default to system light/dark with manual override.

Typography: system sans, optionally bundled Inter after SIL OFL verification; no network fonts. Body 14–16 px, line height 1.45; page title 26/32, section title 18/24, supporting copy >=12 px. Tabular quota numerals, monospace only for diagnostics/IDs. Large, numbered recovery words.

Spacing 4/8/12/16/24/32. Input/button radius 8, card radius 12; pills only for compact labels. Click targets >=36 px desktop, primary buttons >=40 px, browser touch >=44 px. Sidebar 208–224 px, content padding 24–32. Default desktop 1100×740; support 820×600 by collapsing navigation and permitting scroll. No clipped primary actions at 200% text scaling.

## Desktop navigation

Overview / Folders / Restore / Activity / Settings. Footer shows account/server connection; version in About. One dominant primary action per screen. Global issues use persistent banners without blocking unrelated restore operations.

### Overview

- A truthful status card with icon, state, absolute and relative last committed-backup time, and Back up now or Resolve issue.
- Use “Your files are backed up” only when all selected accessible roots are actually committed. Scanning/upload completion alone is insufficient.
- Capacity shows physical used/free/reserved bytes, with pending deletion and held-data explanation. Reclaimed space is not promised before actual collection. Do not double-count shared chunks across categories.
- Watched folders show distinguishing path, last success, availability and pending work.
- Three recent activity entries, not a continuously scrolling log.
- Pending explicit deletion or closure receives a prominent banner linking to review/cancellation. Routine retention can be summarized without an alarming notification for every version.

### Folders

Portal-based Add folder, availability state, enable/disable tracking and exclusions. Explain duplicate/overlapping roots. Unmounted drive: “This folder is unavailable. Existing backups are kept.” Removing a root says “Stop backing up this folder? Existing versions will remain available.” Do not equate root removal with data deletion.

### Restore and pending deletion

Two-pane tree/files layout, breadcrumbs, local search, sizes, latest version and version counts. History labels: recent, daily, anchor, pending deletion and held. Show deleted source files through a filter. Selection checkboxes and Restore selected action; default to new destination, conflict rename/ask, explicit overwrite.

A Pending deletion view lists target, reason, requested time and earliest deletion time. Provide Recall after recovery-management authorization. Successful recall displays “Kept until you release the hold.” Release hold requires confirmation and explains that a new full protection period starts if the version is eligible for pruning. The UI must not claim recalled versions consume no space.

Show a countdown and an exact server-derived UTC timestamp rendered in the user's locale/time zone. Refresh authoritative state before acting. “Eligible for deletion” is different from “Deleted”: cron may run later. If purge already began, show a clear too-late result. Never simulate successful recall optimistically.

### Activity and notifications

Persistent issue history with problems/all filters, support code, human explanation and a useful action. Example: “180 MB more space is needed for this backup. Existing backups are still available.” Explain pending data cannot be immediately purged to make room. Actions include Review storage and Retry.

Notify on meaningful state transitions with cooldown/deduplication. Explicit deletion and account closure are high visibility; aggregate normal retention events. Clearing a badge requires actual resolution, not dismissing an unread notification. Offline notification delivery is not guaranteed. Corruption messages identify affected versions and distinguish detection from repair.

### Settings

Connection, Backup, History and protection, Security, Appearance and notifications, About. Server policy is read-only. Explain the DRAFT fixed-window model only after confirmation: latest ten in each 24-hour window plus older daily recovery points. Never label it “maximum ten stored copies.”

Show deletion-protection duration separately from history retention. Include device revocation/recovery guidance and account closure entry point. User confirmation cannot replace backend authorization. Keep server secrets, detailed cryptographic formats and library names out of routine flows.

## Onboarding and recovery

1. Server URL and alias (empty is allowed); test capabilities without asking for the phrase yet.
2. Server account status determines Create protected storage versus Recover access.
3. For a new account, generate/persist keys safely, explicitly reveal the generated phrase, offer offline save/print and confirm randomly selected word positions. Explain: “These words recover access to your backups. The server does not know them.”
4. Atomically claim the allowed account. A race loser gets an occupied-account explanation and recovery/admin options, not an endless claim retry.
5. Choose multiple roots and exclusions, begin the first backup.
6. Request background/autostart permission with a practical explanation. Denial does not block manual use.

Recover access: server+alias -> fetch envelope -> enter phrase -> decrypt locally -> authenticate -> store desktop keys through keyring -> show old roots as archives. Do not automatically start watching paths that may no longer exist. Incorrect phrase must not create another repository.

## Tray and background behavior

Derive a simple monochrome archive/documents/shield silhouette from the approved icon. Readable at 16/22/24/32 px; badge no more than one third of the icon. Idle: normal mark; running: arrow/ring without mandatory animation; paused: pause; warning: attention/dot; error: exclamation/dot. Color is supplementary.

Menu: status, Open Bakkit, Back up now, Pause/Resume, Review pending deletion when applicable, Quit. Tooltip is helpful but not required for operation. Closure pending replaces misleading backup actions with review/recovery guidance.

Use native portal notifications. If no tray host exists, preserve launcher/window access and explain background operation on first close. Never install a GNOME extension silently. Closing the window does not quit; Quit does.

## Browser recovery and exit

Navigation: Files / History / Pending deletion / Exports / Account / Lock. No backup upload or watched-folder controls. Default session is read-only; specific management actions require fresh scoped authorization. The recovery phrase grants owner authority, so this is not a security boundary against a malicious delivered client.

Unlock page: server/account context, recovery words, clear local-decryption explanation. No URL autofill of secrets. No statement that WASM protects against malicious web code. Memory-only key handling and inactivity lock.

### Export

Show selected roots/items, estimated size, version selection, output method, progress and Cancel. Default: current selected files. Explicit options: entire current account, all recoverable history including pending/held versions. Explain that already-collected versions cannot be recovered.

Use streaming ZIP/ZIP64 where supported. Otherwise offer bounded independent archives and a downloadable index, with a checklist of completed batches and continuation. A user who has no desktop app must still be able to export all data through manageable browser downloads. Show actual tested limits before transfer. Offer a compatible browser or desktop as alternatives, never as the only fallback.

Verify contents during decryption. Partial/corrupt/missing items remain visible; do not mark whole export complete. A download-complete notification does not prove the archive is stored durably or verified on disk. Cancellation releases network/worker resources and read leases.

### Account closure

A dedicated Account page explains what closing does and offers Export first. Export and closure are independent; closing is never automatic after download and never requires the original device.

Confirmation includes account/server identity, server-configured delay and exact earliest deletion timestamp, plus plain consequences: new backups stop; all remaining history and held versions are included; recovery/export/cancellation remain available until purge begins. Explicit confirmation is required. Do not label it Delete now.

After acknowledgment, display CLOSURE_PENDING with Export backups and Cancel account closure actions. New backups are blocked. A newly opened browser can unlock with the same phrase and use those actions. Repeated clicks cannot shorten the countdown.

Cancellation success: “Account closure cancelled. Existing backups are available.” Explain devices must be explicitly reauthorized if sessions/keys were revoked. Pending history is not instantly collected after cancellation. During closure, a version recall action directs the user to cancel account closure first. If irreversible purge already started, report that accurately rather than promising recovery.

## Accessibility and verification

Keyboard-only onboarding, restore, export and lifecycle actions; visible focus, logical tab order and named accessibility nodes. Long names (200 characters), Unicode and embedded newline display safely, with full path copy/tooltip. Test light/dark, 100/150/200% scale, 820×600 and 1440×900. Reduced-motion honored; no necessary animation over 200 ms. No status conveyed only by a color or disappearing toast.

Test Iced with a real screen reader in M0/M6. If essential access is impossible, document the gate and consider a native GTK4 GUI through an ADR; never silently return to a webview. Screenshots of actual states accompany implementation evidence.

## Approved identity and assets

Product name **Bakkit**, technical name `bakkit`, consistent across desktop, browser, notifications, documentation and packages. Final reverse-DNS app ID uses a verified publisher namespace.

The authoritative icon is `assets/bakkit-icon-approved.webp`: terracotta open archive box, three cream documents and cream shield on dark blue woven fabric. The owner selected the dimensional **padded fabric** version. Preserve its soft volumes, weave, seams and shadows; do not replace it with later flat-applique experiments or a new generated image.

Keep the original bytes. Preserve the full square background, proportions, colors and composition; no added lettering, crop or background removal. Textile treatment belongs to the icon, not the entire UI.

Implementation exports: deterministic PNG at 1024, 512, 256, 128, 64 and 32 px, without upscaling beyond source. Record conversion tool/command. The supplied WebP can be used by the browser. The planning package contains the original, not these production exports. A separately simplified monochrome tray derivative is an implementation task, not a change to the approved primary icon.

The standalone SVG concept embeds the approved image and uses English labels. It illustrates the overview only; new lifecycle screens are defined here and must be implemented/tested. Describe the product as backup, not two-way sync.
