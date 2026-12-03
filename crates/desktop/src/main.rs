// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bakkit desktop application. Iced draws its own widgets: there is no webview
//! and no GTK here. Retention rules and cryptography live in the agent and the
//! core; this crate only presents their state.

use bakkit_platform_linux::APP_ID;
use iced::widget::{column, container, text};
use iced::window;
use iced::{Element, Fill};

/// DESIGN.md: default desktop window 1100x740.
const DEFAULT_WINDOW_SIZE: (f32, f32) = (1100.0, 740.0);

struct Desktop;

/// No interaction exists yet, so no message can be constructed.
#[derive(Debug, Clone)]
enum Message {}

impl Desktop {
    fn update(&mut self, message: Message) {
        match message {}
    }

    fn view(&self) -> Element<'_, Message> {
        container(
            column![
                text("Bakkit").size(26),
                text("Not set up yet. This build cannot back up files."),
            ]
            .spacing(12),
        )
        .center(Fill)
        .into()
    }
}

fn main() -> iced::Result {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("bakkit-desktop {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    iced::application(|| Desktop, Desktop::update, Desktop::view)
        .title("Bakkit")
        .window(window::Settings {
            size: DEFAULT_WINDOW_SIZE.into(),
            platform_specific: window::settings::PlatformSpecific {
                application_id: APP_ID.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .run()
}
