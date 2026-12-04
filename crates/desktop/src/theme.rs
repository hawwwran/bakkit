// SPDX-License-Identifier: AGPL-3.0-or-later
//! The looks of the window: DESIGN.md's tokens, type sizes and spacing,
//! and the styles of the few kinds of widget the screens are made of.
//!
//! The border token is a separator and too faint to be a boundary anyone
//! has to find (1.2:1 on the light surface). What has to be found, an
//! input's edge or the focus ring, uses the secondary text colour or the
//! accent, and the test at the end holds every pair in use to DESIGN.md's
//! numbers.

use iced::widget::{button, container, scrollable, text_input};
use iced::{Background, Border, Color, Shadow, Theme};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub dark: bool,
    pub background: Color,
    pub surface: Color,
    pub surface_subtle: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub border: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
}

const fn rgb(hex: u32) -> Color {
    Color {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

pub const LIGHT: Tokens = Tokens {
    dark: false,
    background: rgb(0xF5F7F9),
    surface: rgb(0xFFFFFF),
    surface_subtle: rgb(0xEDF2F5),
    text: rgb(0x172B3A),
    text_secondary: rgb(0x526574),
    border: rgb(0xD8E1E7),
    accent: rgb(0x146F78),
    on_accent: rgb(0xFFFFFF),
    success: rgb(0x246B46),
    warning: rgb(0x865500),
    danger: rgb(0xB33232),
};

pub const DARK: Tokens = Tokens {
    dark: true,
    background: rgb(0x111820),
    surface: rgb(0x19232D),
    surface_subtle: rgb(0x21303C),
    text: rgb(0xEEF4F8),
    text_secondary: rgb(0xB2C1CC),
    border: rgb(0x3C4C59),
    accent: rgb(0x76D2D1),
    on_accent: rgb(0x10232B),
    success: rgb(0x91D4A8),
    warning: rgb(0xF0CC7A),
    danger: rgb(0xFFACAC),
};

pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_5: f32 = 24.0;
pub const SPACE_6: f32 = 32.0;

pub const TEXT_SMALL: f32 = 12.0;
pub const TEXT_BODY: f32 = 14.0;
pub const TEXT_SECTION: f32 = 18.0;
pub const TEXT_TITLE: f32 = 26.0;
/// DESIGN.md: line height 1.45 for body text.
pub const LINE_HEIGHT: f32 = 1.45;

pub const RADIUS_CONTROL: f32 = 8.0;
pub const RADIUS_CARD: f32 = 12.0;
/// DESIGN.md: click targets at least 36 px, primary buttons at least 40.
pub const TARGET: f32 = 36.0;
pub const TARGET_PRIMARY: f32 = 40.0;
pub const SIDEBAR_WIDTH: f32 = 216.0;
/// Narrower than this, the sidebar becomes a row of tabs.
pub const WIDE: f32 = 900.0;

/// What a line of status is about. Never shown by colour alone: every use
/// comes with an icon and words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Good,
    Working,
    Attention,
    Bad,
}

impl Tokens {
    pub fn tone(&self, tone: Tone) -> Color {
        match tone {
            Tone::Neutral => self.text_secondary,
            Tone::Good => self.success,
            Tone::Working => self.accent,
            Tone::Attention => self.warning,
            Tone::Bad => self.danger,
        }
    }

    /// The Iced theme that carries the defaults the styles below do not
    /// set: text colour, window background, selection.
    pub fn theme(&self) -> Theme {
        Theme::custom(
            if self.dark {
                "Bakkit dark"
            } else {
                "Bakkit light"
            },
            iced::theme::Palette {
                background: self.background,
                text: self.text,
                primary: self.accent,
                success: self.success,
                warning: self.warning,
                danger: self.danger,
            },
        )
    }
}

fn border(color: Color, width: f32, radius: f32) -> Border {
    Border {
        color,
        width,
        radius: radius.into(),
    }
}

fn mix(a: Color, b: Color, share_of_b: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * share_of_b,
        g: a.g + (b.g - a.g) * share_of_b,
        b: a.b + (b.b - a.b) * share_of_b,
        a: 1.0,
    }
}

pub fn window(tokens: Tokens) -> container::Style {
    container::Style {
        text_color: Some(tokens.text),
        background: Some(Background::Color(tokens.background)),
        ..container::Style::default()
    }
}

pub fn card(tokens: Tokens) -> container::Style {
    container::Style {
        text_color: Some(tokens.text),
        background: Some(Background::Color(tokens.surface)),
        border: border(tokens.border, 1.0, RADIUS_CARD),
        ..container::Style::default()
    }
}

pub fn sidebar(tokens: Tokens) -> container::Style {
    container::Style {
        text_color: Some(tokens.text),
        background: Some(Background::Color(tokens.surface)),
        border: border(tokens.border, 1.0, 0.0),
        ..container::Style::default()
    }
}

/// A banner: a tinted surface with an edge in the tone's colour. The words
/// inside keep the normal text colour, so the tint carries no meaning the
/// icon and the words do not.
pub fn banner(tokens: Tokens, tone: Tone) -> container::Style {
    let edge = tokens.tone(tone);
    container::Style {
        text_color: Some(tokens.text),
        background: Some(Background::Color(mix(tokens.surface, edge, 0.08))),
        border: border(edge, 1.0, RADIUS_CARD),
        ..container::Style::default()
    }
}

pub fn pill(tokens: Tokens) -> container::Style {
    container::Style {
        text_color: Some(tokens.text),
        background: Some(Background::Color(tokens.surface_subtle)),
        border: border(tokens.border, 1.0, 999.0),
        ..container::Style::default()
    }
}

/// The square of a box to tick. Its edge is the secondary text colour:
/// the border token is too faint to be the only sign of a control.
pub fn tick_box(tokens: Tokens, ticked: bool) -> container::Style {
    container::Style {
        background: Some(Background::Color(if ticked {
            tokens.accent
        } else {
            tokens.surface
        })),
        border: border(
            if ticked {
                tokens.accent
            } else {
                tokens.text_secondary
            },
            1.5,
            4.0,
        ),
        ..container::Style::default()
    }
}

pub fn scrim(tokens: Tokens) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color {
            a: if tokens.dark { 0.7 } else { 0.45 },
            ..rgb(0x0B1218)
        })),
        ..container::Style::default()
    }
}

fn pressed_or_hovered(status: button::Status) -> f32 {
    match status {
        button::Status::Active | button::Status::Disabled => 0.0,
        button::Status::Hovered => 0.12,
        button::Status::Pressed => 0.22,
    }
}

fn disabled(style: button::Style, tokens: Tokens, status: button::Status) -> button::Style {
    if status != button::Status::Disabled {
        return style;
    }
    // Not the secondary text colour at half strength: a disabled control
    // is still read, to learn what would be possible.
    button::Style {
        background: Some(Background::Color(tokens.surface_subtle)),
        text_color: tokens.text_secondary,
        border: border(tokens.border, 1.0, RADIUS_CONTROL),
        ..style
    }
}

pub fn primary(tokens: Tokens, status: button::Status) -> button::Style {
    let fill = mix(tokens.accent, tokens.text, pressed_or_hovered(status));
    let style = button::Style {
        background: Some(Background::Color(fill)),
        text_color: tokens.on_accent,
        border: border(fill, 1.0, RADIUS_CONTROL),
        shadow: Shadow::default(),
        snap: true,
    };
    disabled(style, tokens, status)
}

pub fn secondary(tokens: Tokens, status: button::Status) -> button::Style {
    let fill = mix(
        tokens.surface,
        tokens.text,
        pressed_or_hovered(status) * 0.5,
    );
    let style = button::Style {
        background: Some(Background::Color(fill)),
        text_color: tokens.text,
        border: border(tokens.text_secondary, 1.0, RADIUS_CONTROL),
        shadow: Shadow::default(),
        snap: true,
    };
    disabled(style, tokens, status)
}

/// For an action that takes something away. Outlined, not filled: the
/// confirmation that follows is where the weight belongs.
pub fn destructive(tokens: Tokens, status: button::Status) -> button::Style {
    let fill = mix(
        tokens.surface,
        tokens.danger,
        pressed_or_hovered(status) * 0.6,
    );
    let style = button::Style {
        background: Some(Background::Color(fill)),
        text_color: tokens.danger,
        border: border(tokens.danger, 1.0, RADIUS_CONTROL),
        shadow: Shadow::default(),
        snap: true,
    };
    disabled(style, tokens, status)
}

/// A button that looks like its text until the pointer is on it: rows of
/// a list, navigation entries, links.
pub fn quiet(tokens: Tokens, selected: bool, status: button::Status) -> button::Style {
    let base = if selected {
        tokens.surface_subtle
    } else {
        tokens.surface
    };
    let fill = mix(base, tokens.text, pressed_or_hovered(status) * 0.5);
    button::Style {
        background: (selected || status != button::Status::Active)
            .then_some(Background::Color(fill)),
        text_color: if status == button::Status::Disabled {
            tokens.text_secondary
        } else {
            tokens.text
        },
        // The selected entry is marked by the accent edge as well as the
        // tint, and by its weight in the view.
        border: border(
            if selected {
                tokens.accent
            } else {
                Color::TRANSPARENT
            },
            if selected { 1.0 } else { 0.0 },
            RADIUS_CONTROL,
        ),
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn link(tokens: Tokens, status: button::Status) -> button::Style {
    button::Style {
        background: None,
        text_color: mix(tokens.accent, tokens.text, pressed_or_hovered(status)),
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn input(tokens: Tokens, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(if matches!(status, text_input::Status::Disabled) {
            tokens.surface_subtle
        } else {
            tokens.surface
        }),
        border: border(
            if focused {
                tokens.accent
            } else {
                tokens.text_secondary
            },
            if focused { 2.0 } else { 1.0 },
            RADIUS_CONTROL,
        ),
        icon: tokens.text_secondary,
        placeholder: tokens.text_secondary,
        value: tokens.text,
        selection: mix(tokens.surface, tokens.accent, 0.35),
    }
}

pub fn scroll(tokens: Tokens, status: scrollable::Status) -> scrollable::Style {
    let theme = tokens.theme();
    let mut style = scrollable::default(&theme, status);
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(tokens.text_secondary),
            border: border(Color::TRANSPARENT, 0.0, 4.0),
        },
    };
    style.vertical_rail = rail;
    style.horizontal_rail = rail;
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color) -> f32 {
        let linear = |channel: f32| {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// DESIGN.md: normal text at least 4.5:1, meaningful boundaries at
    /// least 3:1, on every surface the colour is used on.
    #[test]
    fn every_pair_in_use_meets_the_contrast_the_design_asks_for() {
        for tokens in [LIGHT, DARK] {
            let surfaces = [tokens.background, tokens.surface, tokens.surface_subtle];
            let texts = [
                tokens.text,
                tokens.text_secondary,
                tokens.accent,
                tokens.success,
                tokens.warning,
                tokens.danger,
            ];
            for surface in surfaces {
                for text in texts {
                    assert!(
                        contrast(text, surface) >= 4.5,
                        "{text:?} on {surface:?}: {}",
                        contrast(text, surface)
                    );
                }
                // Tinted banners are a surface too.
                for tone in [Tone::Good, Tone::Working, Tone::Attention, Tone::Bad] {
                    let tint = mix(tokens.surface, tokens.tone(tone), 0.08);
                    assert!(contrast(tokens.text, tint) >= 4.5);
                    assert!(contrast(tokens.text_secondary, tint) >= 4.5);
                    assert!(contrast(tokens.tone(tone), tint) >= 3.0);
                }
            }
            assert!(contrast(tokens.on_accent, tokens.accent) >= 4.5);
            // Hovered and pressed fills of the primary button.
            for share in [0.12, 0.22] {
                let fill = mix(tokens.accent, tokens.text, share);
                assert!(
                    contrast(tokens.on_accent, fill) >= 4.5,
                    "{tokens:?} {share}"
                );
            }
        }
    }
}
