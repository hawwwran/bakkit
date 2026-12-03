# ADR 0001: Workspace layout and crate boundaries

Status: accepted (2026-12-03). Confirms the DRAFT workspace of plan section 3.

## Decision

One Cargo workspace, one PHP server directory, one web directory:

| Path | Owns | Must not depend on |
|---|---|---|
| `crates/core` (`bakkit-core`) | repository format, chunking, deduplication, encryption, manifests, restore | GUI, filesystem watching, HTTP, any platform crate |
| `crates/protocol` (`bakkit-protocol`) | versioned API types, canonical signed messages | `bakkit-core`, I/O |
| `crates/agent` (`bakkit-agent`) | filesystem, spool, durable queue, scheduler, all HTTP to the server | GUI |
| `crates/platform-linux` (`bakkit-platform-linux`) | portals, keyring secret, tray, notifications | `bakkit-desktop` |
| `crates/desktop` (`bakkit-desktop`) | Iced UI | its own copy of retention or crypto logic |
| `crates/cli` (`bakkit`) | test and emergency backup/restore on the same core and agent | |
| `crates/wasm` (`bakkit-wasm`) | browser bindings over core and protocol | every desktop, tray, portal and HTTP crate |
| `server/` | PHP API, SQL migrations, cron | |
| `web/` | TypeScript page and worker; decryption and ZIP creation in the browser | |

The API version (`bakkit_protocol::API_VERSION`) and the repository format
version (`bakkit_core::REPOSITORY_FORMAT_VERSION`) are separate numbers, as
plan section 12 requires. `bakkit-protocol` does not depend on `bakkit-core`
so that a format change cannot silently change wire types.

`unsafe_code` is forbidden for the whole workspace.

## How it is checked

`scripts/verify --milestone M0` builds `bakkit-core` and `bakkit-protocol` for
`wasm32-unknown-unknown` and fails when `cargo tree -p bakkit-wasm` contains
`iced`, `ksni`, `ashpd`, `ureq`, `tokio`, `zbus` or a desktop-side workspace
crate.

## Platform abstraction

The plan asks for platform services behind a `PlatformServices` abstraction.
The trait is not defined yet: its shape depends on what the agent needs
(M5) and on what the portal spike shows the platform can deliver (gate G4).
Until then `bakkit-platform-linux` is the only crate that may name a portal,
the tray or the keyring.
