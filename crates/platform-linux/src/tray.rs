// SPDX-License-Identifier: AGPL-3.0-or-later
//! The tray item, as a StatusNotifierItem (`org.kde.StatusNotifierItem`).
//!
//! What it shows is decided elsewhere and handed over as a [`TrayLook`];
//! what a person picks in its menu comes back as the command the look
//! carried. A desktop without a tray host is a supported situation: the
//! item waits for one and the window stays reachable from the launcher.
//!
//! The icons are the symbolic derivatives of the approved icon in
//! `assets/tray`. A host finds them by name: in the icon theme when a
//! package installed them there, and otherwise below the directory this
//! module writes them to and names as the item's `IconThemePath`.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ksni::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};

use crate::APP_ID;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayIcon {
    Protected,
    Working,
    Paused,
    Attention,
    Problem,
    Offline,
    Setup,
}

macro_rules! icon_files {
    ($($icon:ident: $state:literal;)*) => {
        impl TrayIcon {
            pub const ALL: &[Self] = &[$(Self::$icon),*];

            /// The icon's name in an icon theme. It starts with the
            /// application ID: only such names leave a Flatpak sandbox.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$icon => concat!("com.hawwwran.bakkit-", $state, "-symbolic"),)*
                }
            }

            const fn svg(self) -> &'static str {
                match self {
                    $(Self::$icon => include_str!(concat!(
                        "../../../assets/tray/com.hawwwran.bakkit-", $state, "-symbolic.svg"
                    )),)*
                }
            }
        }
    };
}

icon_files! {
    Protected: "protected";
    Working: "working";
    Paused: "paused";
    Attention: "attention";
    Problem: "problem";
    Offline: "offline";
    Setup: "setup";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEntry<C> {
    Separator,
    Command { label: String, command: C },
}

/// What the tray shows at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayLook<C> {
    pub icon: TrayIcon,
    /// One line: the first entry of the menu, which does nothing, and
    /// the tooltip.
    pub status: String,
    pub entries: Vec<TrayEntry<C>>,
    /// What a click on the icon itself asks for, where the host tells
    /// clicks from opening the menu.
    pub on_click: C,
}

struct Item<C> {
    look: TrayLook<C>,
    icon_theme_path: String,
    on_command: Arc<dyn Fn(C) + Send + Sync>,
}

impl<C: Clone + Send + 'static> ksni::Tray for Item<C> {
    fn id(&self) -> String {
        APP_ID.to_owned()
    }

    fn title(&self) -> String {
        "Bakkit".to_owned()
    }

    fn icon_name(&self) -> String {
        self.look.icon.name().to_owned()
    }

    fn icon_theme_path(&self) -> String {
        self.icon_theme_path.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Bakkit".to_owned(),
            description: self.look.status.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.on_command)(self.look.on_click.clone());
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let status = MenuItem::Standard(StandardItem {
            label: escaped(&self.look.status),
            enabled: false,
            ..Default::default()
        });
        let entries = self.look.entries.iter().map(|entry| match entry {
            TrayEntry::Separator => MenuItem::Separator,
            TrayEntry::Command { label, command } => {
                let command = command.clone();
                MenuItem::Standard(StandardItem {
                    label: escaped(label),
                    activate: Box::new(move |item: &mut Self| {
                        (item.on_command)(command.clone());
                    }),
                    ..Default::default()
                })
            }
        });
        std::iter::once(status).chain(entries).collect()
    }
}

/// A menu label takes a single underscore for the mark of an access key.
fn escaped(label: &str) -> String {
    label.replace('_', "__")
}

/// Writes the icons below `directory` and returns the path a host is
/// given: one that ends in `icons`, which Plasma insists on, with the
/// files both in the layout of the hicolor theme and beside it, which is
/// where a host that takes the path for a plain directory looks.
fn write_icons(directory: &Path) -> io::Result<PathBuf> {
    let icons = directory.join("icons");
    let themed = icons.join("hicolor/symbolic/apps");
    std::fs::create_dir_all(&themed)?;
    for icon in TrayIcon::ALL {
        let file = format!("{}.svg", icon.name());
        for place in [&icons, &themed] {
            let path = place.join(&file);
            // Left alone when it is there already: a host may be reading it.
            if std::fs::read(&path).ok().as_deref() != Some(icon.svg().as_bytes()) {
                std::fs::write(&path, icon.svg())?;
            }
        }
    }
    Ok(icons)
}

pub struct Tray<C> {
    handle: ksni::Handle<Item<C>>,
    shown: TrayLook<C>,
}

impl<C: Clone + PartialEq + Send + 'static> Tray<C> {
    /// Offers the item to the desktop's tray host, now or when one
    /// appears: at login this program may be the earlier of the two.
    /// Fails without a session bus. `directory` is where the icons go; it
    /// has to be one the host can read, and it is not cleaned up: a host
    /// may read an icon after the item is gone.
    pub async fn start(
        directory: &Path,
        look: TrayLook<C>,
        on_command: impl Fn(C) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let icon_theme_path = write_icons(directory)
            .map_err(|error| format!("the tray icons could not be written: {error}"))?
            .to_string_lossy()
            .into_owned();
        let item = Item {
            look: look.clone(),
            icon_theme_path,
            on_command: Arc::new(on_command),
        };
        let handle = item
            // A sandboxed program cannot own the item's well-known name.
            .disable_dbus_name(ashpd::is_sandboxed())
            .assume_sni_available(true)
            .spawn()
            .await
            .map_err(|error| error.to_string())?;
        Ok(Self {
            handle,
            shown: look,
        })
    }

    /// Changes what is shown; the host hears of it only when it differs.
    /// False when the item is gone for good.
    pub async fn show(&mut self, look: TrayLook<C>) -> bool {
        if look == self.shown {
            return !self.handle.is_closed();
        }
        self.shown = look.clone();
        self.handle
            .update(move |item| item.look = look)
            .await
            .is_some()
    }

    pub async fn stop(self) {
        self.handle.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_written_where_a_host_looks_and_carries_the_application_id() {
        let directory = std::env::temp_dir().join(format!("bakkit-tray-{}", std::process::id()));
        let icons = write_icons(&directory).expect("written");
        assert!(icons.ends_with("icons"));
        for icon in TrayIcon::ALL {
            assert!(icon.name().starts_with(APP_ID), "{}", icon.name());
            assert!(icon.name().ends_with("-symbolic"));
            let file = format!("{}.svg", icon.name());
            for path in [
                icons.join(&file),
                icons.join("hicolor/symbolic/apps").join(&file),
            ] {
                let written = std::fs::read_to_string(&path).expect("the icon is there");
                assert_eq!(written, icon.svg());
                // One colour that the panel may replace: nothing else.
                assert!(written.contains("currentColor"));
                assert!(!written.contains("stroke") && !written.contains("mask"));
            }
        }
        // A second start finds them and leaves them as they are.
        write_icons(&directory).expect("written again");
        std::fs::remove_dir_all(&directory).expect("removed");
    }

    #[test]
    fn an_underscore_in_a_label_is_shown_as_one() {
        assert_eq!(escaped("my_folder"), "my__folder");
    }
}
