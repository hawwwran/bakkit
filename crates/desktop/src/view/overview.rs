// SPDX-License-Identifier: AGPL-3.0-or-later
//! Overview: what is protected, since when, what is in the way, how much
//! room is left. Within five seconds, without a number that needs
//! explaining.

use bakkit_agent::agent::AgentState;
use iced::widget::{Space, column, container, row};
use iced::{Alignment, Length};

use super::{
    El, Kind, action_button, body, card, label, muted, name_label, section, status_line, title,
    weight, wrap_row,
};
use crate::facts;
use crate::icons::icon;
use crate::model::{Message, Model, Screen};
use crate::text as tr;
use crate::theme;

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(super) fn view<'a>(model: &'a Model, banners: El<'a>) -> El<'a> {
    let mut screen = column![
        title(model, tr::screen(model.lang, Screen::Overview)),
        status_card(model),
        banners,
    ]
    .spacing(theme::SPACE_4);
    if asks_start_at_login(model) {
        screen = screen.push(start_at_login_card(model));
    }
    screen
        .push(capacity_card(model))
        .push(folders_card(model))
        .push(recent_card(model))
        .into()
}

/// Step 6 of setting up (DESIGN.md): asked once there are folders to back
/// up, until it is answered, and never in the way of anything else.
fn asks_start_at_login(model: &Model) -> bool {
    model.start_at_login.is_none()
        && model.status.state != AgentState::InitialSetup
        && !model.status.roots.is_empty()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn start_at_login_card(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let idle = model.start_at_login_asked.is_none();
    card(
        tokens,
        column![
            section(model, tr::start_at_login_question(lang)),
            body(model, tr::start_at_login_detail(lang)),
            row![
                super::plain_button(
                    tokens,
                    tr::start_at_login(lang),
                    Kind::Primary,
                    idle.then_some(Message::StartAtLogin(true)),
                ),
                super::plain_button(
                    tokens,
                    tr::not_now(lang),
                    Kind::Secondary,
                    idle.then_some(Message::NotAtLogin),
                ),
            ]
            .spacing(theme::SPACE_2)
            .wrap(),
        ]
        .spacing(theme::SPACE_3),
    )
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn status_card(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let said = facts::headline(model.lang, &model.clock, &model.status);
    let mut words = column![
        label(said.title, theme::TEXT_SECTION, tokens.text)
            .font(weight(true))
            .line_height(24.0 / 18.0)
    ]
    .spacing(theme::SPACE_1)
    .width(Length::Fill);
    for line in said.lines {
        words = words.push(name_label(&line, theme::TEXT_BODY, tokens.text_secondary));
    }
    let facts = row![icon(said.icon, 36.0, tokens.tone(said.tone)), words]
        .spacing(theme::SPACE_4)
        .align_y(Alignment::Start);
    let button = said.action.map_or_else(
        || Space::new().into(),
        |action| action_button(model, action, Kind::Primary),
    );
    card(tokens, wrap_row(model, facts.into(), button))
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn capacity_card(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let mut content = column![section(model, tr::capacity(lang))].spacing(theme::SPACE_3);
    match (&model.lifecycle, &model.lifecycle_error) {
        (Some(lifecycle), _) => {
            let shown = facts::capacity(lang, &lifecycle.bytes);
            content = content
                .push(label(shown.summary, theme::TEXT_BODY, tokens.text).font(weight(true)));
            if let Some(shares) = shown.shares {
                content = content.push(bar(model, shares.stored, shares.reserved));
            }
            for line in shown.lines {
                content = content.push(muted(model, line));
            }
        }
        (None, Some(error)) => {
            content = content
                .push(muted(model, tr::capacity_unknown(lang)))
                .push(muted(model, error.as_str()));
        }
        (None, None) => content = content.push(muted(model, tr::capacity_unknown(lang))),
    }
    card(tokens, content)
}

/// Stored, reserved and free as one bar. The numbers are beside it in
/// words; the bar adds nothing that they do not say.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn bar<'a>(model: &Model, stored: f32, reserved: f32) -> El<'a> {
    let tokens = model.tokens;
    // FillPortion counts in whole parts.
    let parts = |share: f32| (share * 1000.0).round() as u16;
    let segment = |share: f32, color| -> El<'a> {
        container(Space::new())
            .width(Length::FillPortion(parts(share).max(1)))
            .height(10)
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(color)),
                ..container::Style::default()
            })
            .into()
    };
    let free = (1.0 - stored - reserved).max(0.0);
    let mut segments = row![];
    for (share, color) in [
        (stored, tokens.accent),
        (reserved, tokens.text_secondary),
        (free, tokens.surface_subtle),
    ] {
        if parts(share) > 0 {
            segments = segments.push(segment(share, color));
        }
    }
    container(segments)
        .width(Length::Fill)
        .style(move |_| container::Style {
            border: iced::Border {
                color: tokens.text_secondary,
                width: 1.0,
                radius: 2.0.into(),
            },
            ..container::Style::default()
        })
        .padding(1)
        .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn folders_card(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let mut content =
        column![section(model, tr::screen(lang, Screen::Folders))].spacing(theme::SPACE_3);
    if model.status.roots.is_empty() {
        content = content.push(muted(model, tr::no_folder_detail(lang)));
    }
    for root in &model.status.roots {
        let line = facts::root_line(lang, root);
        let mut words = column![
            name_label(&root.path, theme::TEXT_BODY, tokens.text).font(weight(true)),
            status_line(tokens, line.icon, line.tone, line.state, theme::TEXT_SMALL),
        ]
        .spacing(2);
        if let Some(detail) = line.detail {
            words = words.push(name_label(
                &detail,
                theme::TEXT_SMALL,
                tokens.text_secondary,
            ));
        }
        content = content.push(words);
    }
    content = content.push(super::plain_button(
        tokens,
        tr::manage_folders(lang),
        Kind::Link,
        Some(Message::Go(Screen::Folders)),
    ));
    card(tokens, content)
}

/// The three latest things worth knowing, not a log.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn recent_card(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let mut content = column![section(model, tr::recent(lang))].spacing(theme::SPACE_3);
    let mut issues: Vec<_> = model.status.issues.iter().collect();
    issues.sort_by_key(|issue| std::cmp::Reverse(issue.last_seen));
    if issues.is_empty() {
        content = content.push(muted(model, tr::nothing_recent(lang)));
    }
    for issue in issues.into_iter().take(3) {
        let line = facts::issue_line(lang, issue);
        content = content.push(
            column![
                status_line(tokens, line.icon, line.tone, line.title, theme::TEXT_BODY),
                body(model, tr::ago(lang, &model.clock, issue.last_seen)),
            ]
            .spacing(2),
        );
    }
    content = content.push(super::plain_button(
        tokens,
        tr::all_activity(lang),
        Kind::Link,
        Some(Message::Go(Screen::Activity)),
    ));
    card(tokens, content)
}
