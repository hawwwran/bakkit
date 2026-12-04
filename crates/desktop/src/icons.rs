// SPDX-License-Identifier: AGPL-3.0-or-later
//! The line icons of the window, drawn for it: 24 units square, two units
//! of stroke, no fill. An icon always stands beside the words it belongs
//! to (DESIGN.md: status is never colour alone, and never an icon alone).

use iced::widget::svg;
use iced::{Color, Element, Length};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Check,
    Sync,
    Pause,
    Offline,
    Lock,
    Warning,
    Problem,
    Info,
    Folder,
    File,
    Shield,
    Restore,
    List,
    Sliders,
    Plus,
    Clock,
    Chevron,
    Up,
}

impl Icon {
    fn shapes(self) -> &'static str {
        match self {
            Self::Check => r#"<circle cx="12" cy="12" r="9"/><path d="M8 12.5l3 3 5-6"/>"#,
            Self::Sync => {
                r#"<path d="M20 12a8 8 0 0 1-14.5 4.5M4 12a8 8 0 0 1 14.5-4.5"/><path d="M18.5 3.5v4h-4M5.5 20.5v-4h4"/>"#
            }
            Self::Pause => r#"<circle cx="12" cy="12" r="9"/><path d="M10 9v6M14 9v6"/>"#,
            Self::Offline => {
                r#"<path d="M7 18h10a4 4 0 0 0 .5-8 6 6 0 0 0-11.3 1.5A3.5 3.5 0 0 0 7 18z"/><path d="M4 4l16 16"/>"#
            }
            Self::Lock => {
                r#"<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>"#
            }
            Self::Warning => r#"<path d="M12 4l9 16H3z"/><path d="M12 10v4M12 17v.5"/>"#,
            Self::Problem => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7.5v5.5M12 16v.5"/>"#,
            Self::Info => r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v5.5M12 7.5v.5"/>"#,
            Self::Folder => {
                r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#
            }
            Self::File => {
                r#"<path d="M7 3h7l4 4v12a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M14 3v4h4"/>"#
            }
            Self::Shield => r#"<path d="M12 3l7 3v5c0 4.500-3 8-7 10-4-2-7-5.500-7-10V6z"/>"#,
            Self::Restore => {
                r#"<path d="M4 12a8 8 0 1 0 2.500-5.800"/><path d="M4 4v4.500h4.500"/><path d="M12 8v4l3 2"/>"#
            }
            Self::List => r#"<path d="M5 7h14M5 12h14M5 17h9"/>"#,
            Self::Sliders => {
                r#"<path d="M5 7h8M17 7h2M5 17h2M11 17h8"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>"#
            }
            Self::Plus => r#"<path d="M12 5v14M5 12h14"/>"#,
            Self::Clock => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#,
            Self::Chevron => r#"<path d="M9 6l6 6-6 6"/>"#,
            Self::Up => r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#,
        }
    }

    /// The icon as an SVG document. The stroke's colour is replaced when
    /// it is drawn.
    pub fn document(self) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
            self.shapes()
        )
    }
}

pub fn icon<'a, Message: 'a>(icon: Icon, size: f32, color: Color) -> Element<'a, Message> {
    svg(svg::Handle::from_memory(icon.document().into_bytes()))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_, _| svg::Style { color: Some(color) })
        .into()
}
