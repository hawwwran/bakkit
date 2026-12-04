// SPDX-License-Identifier: AGPL-3.0-or-later
//! Linux desktop integration: XDG portals, the keyring-backed app secret, the
//! StatusNotifier tray, notifications and starting at login. Other crates
//! reach the desktop only through this one, so a later platform gets its own
//! crate beside it instead of `cfg` branches spread across the UI and the
//! agent.

mod chooser;
mod keyring;
mod login;
mod notify;
mod tray;

pub use chooser::{choose_folder, path_from_file_uri};
pub use keyring::PortalSecret;
pub use login::{start_at_login, starts_at_login};
pub use notify::{Notice, Notifier};
pub use tray::{Tray, TrayEntry, TrayIcon, TrayLook};

/// Reverse-DNS application ID: the Flatpak ID, the `.desktop` and icon file
/// name, the Wayland `app_id` and the D-Bus name all derive from it.
pub const APP_ID: &str = "com.hawwwran.bakkit";
