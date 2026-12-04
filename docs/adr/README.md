# Architecture decision records

One file per decision, numbered in the order they were made. An ADR records a
choice the implementation plan left open (DRAFT) or a gate it asked to settle
(GATE), with the reason. Changing a decision means a new ADR that supersedes
the old one; the old file stays.

Status values: `accepted`, `proposed` (waiting for the owner), `superseded`.

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-workspace-layout.md) | Workspace layout and crate boundaries | accepted |
| [0002](0002-toolchain-and-dependency-pinning.md) | Toolchain and dependency pinning, 14-day minimum release age | accepted |
| [0003](0003-server-runtime.md) | PHP server without runtime dependencies; configuration and migrations as PHP files | accepted; its database parts superseded by 0015 |
| [0004](0004-application-id.md) | Application ID `com.hawwwran.bakkit` | accepted |
| [0005](0005-verification-and-evidence.md) | Verifier, manual-check register and evidence files | accepted |
| [0006](0006-http-client.md) | Blocking HTTP client, redirects never followed | accepted |
| [0007](0007-format-v1-keys-nonces-objects.md) | Repository format v1: canonical encoding, keys, nonces, objects, envelope | accepted |
| [0008](0008-accounts-keys-signed-messages-roles.md) | Accounts, key roles, signed messages, sessions and management operations | accepted |
| [0009](0009-uploads-commits-storage-quota.md) | Uploads, signed commits, storage layout, quota accounting and the reconciler | accepted |
| [0010](0010-history-and-protected-deletion.md) | Retention, version states, delayed collection, read leases, account closure, quarantine and the clock guard | accepted; the retention windows of its section 2 wait for gate G1 |
| [0011](0011-background-agent.md) | The background agent: one instance, local state, the key vault under the keyring's secret, roots, what counts as changed or deleted, watching and rescans, the offline spool, states and issues | accepted |
| [0012](0012-desktop-window.md) | The desktop window: one process, pure view and update, who does what with which key, what the screens may say, keyboard, tray and notifications, icon exports | accepted; screen-reader access waits for gate G9 |
| [0013](0013-browser-recovery.md) | Recovery and account exit in the browser: one client with two transports, keys in a worker only, export as ZIP64 in steps with an index that never says more than is true, saving straight into a file or as bounded archives | accepted |
| [0014](0014-distribution-and-upgrades.md) | Delivery and upgrades: a reproducible server ZIP installed beside its predecessor and switched by two stubs, a schema guard on every request, the Flatpak built offline with the tested toolchain into a signed repository with stable and beta, the program's state versioned, start at login through the Background portal | accepted |
| [0015](0015-sqlite.md) | One SQLite file instead of a database server: IMMEDIATE transactions in place of row locks, STRICT tables with byte strings as TEXT, migrations in one transaction | accepted |

Open gates are tracked in [../gates.md](../gates.md).
