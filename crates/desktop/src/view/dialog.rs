// SPDX-License-Identifier: AGPL-3.0-or-later
//! Questions asked on top of the window: a confirmation, the notice at
//! the first close, the recovery words for one operation. A dialog names
//! what will happen in its button; none says just "OK".

use iced::Length;
use iced::widget::{center, column, container, opaque, row, scrollable};

use super::{El, Kind, body, input, label, muted, name_label, plain_button, section};
use crate::model::{Dialog, Message, Model, Purpose};
use crate::text as tr;
use crate::theme::{self, Tone};

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(super) fn view<'a>(model: &'a Model, dialog: &'a Dialog) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    let cancel =
        |words: &'a str| plain_button(tokens, words, Kind::Secondary, Some(Message::DialogCancel));
    let content: El<'a> = match dialog {
        Dialog::FirstClose => column![
            section(model, tr::first_close_title(lang)),
            body(model, tr::first_close_detail(lang)),
            row![
                plain_button(
                    tokens,
                    tr::keep_running(lang),
                    Kind::Primary,
                    Some(Message::DialogConfirm)
                ),
                plain_button(
                    tokens,
                    tr::quit(lang),
                    Kind::Secondary,
                    Some(Message::QuitNow)
                ),
            ]
            .spacing(theme::SPACE_2)
            .wrap(),
        ]
        .spacing(theme::SPACE_3)
        .into(),
        Dialog::Quit => column![
            section(model, tr::quit_title(lang)),
            body(model, tr::quit_detail(lang)),
            row![
                plain_button(
                    tokens,
                    tr::quit(lang),
                    Kind::Primary,
                    Some(Message::DialogConfirm)
                ),
                cancel(tr::keep_running(lang)),
            ]
            .spacing(theme::SPACE_2)
            .wrap(),
        ]
        .spacing(theme::SPACE_3)
        .into(),
        Dialog::RemoveFolder { path } => column![
            section(model, tr::remove_folder_title(lang)),
            name_label(path, theme::TEXT_BODY, tokens.text),
            body(model, tr::remove_folder_detail(lang)),
            row![
                plain_button(
                    tokens,
                    tr::stop_backing_up(lang),
                    Kind::Primary,
                    Some(Message::DialogConfirm)
                ),
                cancel(tr::cancel(lang)),
            ]
            .spacing(theme::SPACE_2)
            .wrap(),
        ]
        .spacing(theme::SPACE_3)
        .into(),
        Dialog::ConfirmEmpty { path } => column![
            section(model, tr::confirm_empty_title(lang)),
            name_label(path, theme::TEXT_BODY, tokens.text),
            body(model, tr::confirm_empty_detail(lang)),
            row![
                plain_button(
                    tokens,
                    tr::confirm_empty_button(lang),
                    Kind::Destructive,
                    Some(Message::DialogConfirm)
                ),
                cancel(tr::cancel(lang)),
            ]
            .spacing(theme::SPACE_2)
            .wrap(),
        ]
        .spacing(theme::SPACE_3)
        .into(),
        Dialog::Words {
            purpose,
            input: words,
            busy,
            error,
        } => {
            let (heading, detail, confirm, kind) = purpose_words(model, purpose);
            let mut content = column![section(model, heading)].spacing(theme::SPACE_3);
            if let Purpose::RemoveVersion { path, .. }
            | Purpose::Recall { path, .. }
            | Purpose::ReleaseHold { path, .. } = purpose
            {
                content = content.push(name_label(path, theme::TEXT_BODY, tokens.text));
            }
            for line in detail {
                content = content.push(body(model, line));
            }
            content = content.push(muted(model, tr::words_for_this(lang))).push(
                input(
                    model,
                    tr::words_placeholder(lang),
                    words,
                    Message::DialogInput,
                )
                .on_submit(Message::DialogConfirm)
                .secure(true),
            );
            if let Some(error) = error {
                content = content.push(
                    container(label(error.as_str(), theme::TEXT_BODY, tokens.text))
                        .padding(theme::SPACE_3)
                        .width(Length::Fill)
                        .style(move |_| theme::banner(tokens, Tone::Bad)),
                );
            }
            let ready = !*busy && !words.trim().is_empty();
            content
                .push(
                    row![
                        plain_button(
                            tokens,
                            if *busy { tr::working(lang) } else { confirm },
                            kind,
                            ready.then_some(Message::DialogConfirm)
                        ),
                        plain_button(
                            tokens,
                            tr::cancel(lang),
                            Kind::Secondary,
                            (!*busy).then_some(Message::DialogCancel)
                        ),
                    ]
                    .spacing(theme::SPACE_2)
                    .wrap(),
                )
                .into()
        }
    };
    let sheet = container(scrollable(container(content).padding(theme::SPACE_5)))
        .max_width(560)
        .style(move |_| theme::card(tokens));
    opaque(
        center(sheet)
            .padding(theme::SPACE_4)
            .style(move |_| theme::scrim(tokens)),
    )
}

/// Heading, what will happen, the button's words and its weight.
fn purpose_words(
    model: &Model,
    purpose: &Purpose,
) -> (&'static str, Vec<String>, &'static str, Kind) {
    let lang = model.lang;
    let days = model
        .lifecycle
        .as_ref()
        .map(|lifecycle| lifecycle.policy.deletion_protection_days);
    match purpose {
        Purpose::RemoveVersion { .. } => (
            tr::remove_version_title(lang),
            vec![tr::remove_version_detail(lang, days)],
            tr::remove_version_button(lang),
            Kind::Destructive,
        ),
        Purpose::Recall { .. } => (
            tr::recall_title(lang),
            vec![tr::recall_detail(lang).to_owned()],
            tr::recall_button(lang),
            Kind::Primary,
        ),
        Purpose::ReleaseHold { .. } => (
            tr::release_title(lang),
            vec![tr::release_detail(lang).to_owned()],
            tr::release_button(lang),
            Kind::Destructive,
        ),
        Purpose::CloseAccount => {
            let mut lines = vec![tr::close_identity(
                lang,
                model.status.alias.as_deref().unwrap_or_default(),
                model.status.server_url.as_deref().unwrap_or_default(),
            )];
            // Counted from the server's clock, as the server will count:
            // a little early is still "not before".
            let from = model
                .lifecycle
                .as_ref()
                .map_or(model.clock.now, |lifecycle| lifecycle.server_time);
            lines.push(tr::close_consequences(lang, &model.clock, from, days));
            (
                tr::close_account(lang),
                lines,
                tr::close_account_button(lang),
                Kind::Destructive,
            )
        }
        Purpose::CancelClosure => (
            tr::cancel_closure(lang),
            vec![tr::cancel_closure_detail(lang).to_owned()],
            tr::cancel_closure(lang),
            Kind::Primary,
        ),
        Purpose::Unlock => (
            tr::unlock_title(lang),
            vec![tr::unlock_detail(lang).to_owned()],
            tr::unlock_button(lang),
            Kind::Primary,
        ),
    }
}
