// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bakkit desktop application. Iced draws its own widgets: there is no webview
//! and no GTK here. Retention rules and cryptography live in the agent and the
//! core; this crate only presents their state.

mod background;

use std::process::ExitCode;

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

const USAGE: &str = "\
Usage:
  bakkit-desktop
      Open the window.
  bakkit-desktop --background
      Run the background agent without a window, until `bakkit agent quit`.
  bakkit-desktop --setup [--alias <name>] [--allow-loopback-http] <server-url>
      Set this device up. For an account nobody has claimed, prints the 24
      recovery words, once; for an existing account, reads them from
      standard input. Needs the desktop's keyring: the device's keys are
      kept nowhere else.
  bakkit-desktop --version";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match arguments.first().map(String::as_str) {
        None => return window(),
        Some("--version") => {
            println!("bakkit-desktop {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--background") if arguments.len() == 1 => background::run(),
        Some("--setup") => background::set_up(&arguments[1..]),
        Some(_) => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn window() -> ExitCode {
    match open_window() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn open_window() -> iced::Result {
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
