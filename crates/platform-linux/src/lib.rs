// SPDX-License-Identifier: AGPL-3.0-or-later
//! Linux desktop integration: XDG portals, the keyring-backed app secret, the
//! StatusNotifier tray and notifications. Other crates reach the desktop only
//! through this one, so a later platform gets its own crate beside it instead
//! of `cfg` branches spread across the UI and the agent.

mod keyring;

pub use keyring::PortalSecret;

/// Reverse-DNS application ID: the Flatpak ID, the `.desktop` and icon file
/// name, the Wayland `app_id` and the D-Bus name all derive from it.
pub const APP_ID: &str = "com.hawwwran.bakkit";
