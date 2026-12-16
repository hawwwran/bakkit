// SPDX-License-Identifier: AGPL-3.0-or-later
//! Activity: the issues the agent holds, problems first, each with what
//! it means, the code to quote when asking for help, and what can be
//! done; and what the server recorded about removals.

use iced::Length;
use iced::widget::{column, row};

use super::{
    El, Kind, action_button, card, choice, label, muted, name_label, plain_button, section,
    status_line, title,
};
use crate::facts;
use crate::model::{Message, Model, Screen};
use crate::text as tr;
use crate::theme;

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(super) fn view(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let mut issues: Vec<_> = model
        .status
        .issues
        .iter()
        .filter(|issue| model.activity_all || facts::is_problem(issue))
        .collect();
    // Problems before notices, the latest first within each.
    issues.sort_by_key(|issue| {
        (
            !facts::is_problem(issue),
            std::cmp::Reverse(issue.last_seen),
        )
    });

    let mut list = column![].spacing(theme::SPACE_4);
    if issues.is_empty() {
        list = list.push(muted(
            model,
            if model.activity_all {
                tr::nothing_recent(lang)
            } else {
                tr::no_problems(lang)
            },
        ));
    }
    for issue in issues {
        let line = facts::issue_line(lang, issue);
        let seen = tr::issue_seen(
            lang,
            &model.clock,
            issue.first_seen,
            issue.last_seen,
            issue.count,
        );
        let words = column![
            status_line(tokens, line.icon, line.tone, line.title, theme::TEXT_BODY),
            name_label(&line.detail, theme::TEXT_BODY, tokens.text),
            label(seen, theme::TEXT_SMALL, tokens.text_secondary),
            label(
                tr::support_code(lang, &line.code),
                theme::TEXT_SMALL,
                tokens.text_secondary
            )
            .font(iced::Font::MONOSPACE),
        ]
        .spacing(theme::SPACE_1)
        .width(Length::Fill);
        let mut buttons = row![].spacing(theme::SPACE_2);
        if let Some(action) = line.action {
            buttons = buttons.push(action_button(model, action, Kind::Secondary));
        }
        if line.dismissable {
            buttons = buttons.push(plain_button(
                tokens,
                tr::dismiss(lang),
                Kind::Secondary,
                (!model.busy).then(|| Message::DismissIssues(line.code.clone())),
            ));
        }
        list = list.push(super::wrap_row(model, words.into(), buttons.wrap().into()));
    }

    let mut page = column![
        title(model, tr::screen(lang, Screen::Activity)),
        choice(
            model,
            &[
                (false, tr::filter_problems(lang)),
                (true, tr::filter_all(lang))
            ],
            model.activity_all,
            Message::ShowAllActivity,
        ),
        card(tokens, list),
    ]
    .spacing(theme::SPACE_4);

    if model.activity_all {
        let mut events = column![section(model, tr::server_events(lang))].spacing(theme::SPACE_3);
        if model.events.is_empty() {
            events = events.push(muted(model, tr::no_server_events(lang)));
        }
        for event in model.events.iter().rev().take(50) {
            events = events.push(
                column![
                    label(
                        tr::event(lang, &model.clock, event),
                        theme::TEXT_BODY,
                        tokens.text
                    ),
                    label(
                        tr::date_time(lang, &model.clock, event.created_at),
                        theme::TEXT_SMALL,
                        tokens.text_secondary
                    ),
                ]
                .spacing(2),
            );
        }
        page = page.push(card(tokens, events));
    }
    page.into()
}
