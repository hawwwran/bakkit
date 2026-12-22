// SPDX-License-Identifier: AGPL-3.0-or-later
//! Setting a device up: where the server is; then, for an account nobody
//! has claimed, the recovery words shown, written down and checked before
//! anything is sent; for an account with backups, the words that open it.
//!
//! The words are shown before the claim is sent, so that an answer that
//! gets lost cannot leave a claimed account whose words nobody has seen.

use iced::widget::{column, container, row};
use iced::{Alignment, Length};

use super::{
    El, Kind, body, card, input, label, muted, plain_button, section, tick, title, weight,
};
use crate::icons::{Icon, icon};
use crate::model::{Message, Model, Setup, SetupStep};
use crate::text as tr;
use crate::theme::{self, Tone};

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(super) fn view<'a>(model: &'a Model, setup: &'a Setup) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    let mut page = column![title(model, tr::setup_title(lang))].spacing(theme::SPACE_4);
    if let Some(error) = &setup.error {
        page = page.push(
            container(
                row![
                    icon(Icon::Problem, 20.0, tokens.danger),
                    label(error.as_str(), theme::TEXT_BODY, tokens.text).width(Length::Fill)
                ]
                .spacing(theme::SPACE_3),
            )
            .padding(theme::SPACE_4)
            .width(Length::Fill)
            .style(move |_| theme::banner(tokens, Tone::Bad)),
        );
    }
    let step = match &setup.step {
        SetupStep::Server => server(model, setup),
        SetupStep::ShowWords {
            words,
            written_down,
            copied,
            ..
        } => show_words(model, setup, words, *written_down, *copied),
        SetupStep::ConfirmWords {
            positions, answers, ..
        } => confirm_words(model, setup, positions, answers),
        SetupStep::EnterWords { input } => enter_words(model, setup, input),
        SetupStep::Occupied => occupied(model),
    };
    container(page.push(card(tokens, step)))
        .max_width(720)
        .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn buttons<'a>(model: &Model, setup: &Setup, forward: &'a str, ready: bool) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    let forward = if setup.busy {
        tr::working(lang)
    } else {
        forward
    };
    let back = if setup.step == SetupStep::Server {
        plain_button(
            tokens,
            tr::cancel(lang),
            Kind::Secondary,
            (!setup.busy).then_some(Message::SetupCancel),
        )
    } else {
        plain_button(
            tokens,
            tr::back(lang),
            Kind::Secondary,
            (!setup.busy).then_some(Message::SetupBack),
        )
    };
    row![
        plain_button(
            tokens,
            forward,
            Kind::Primary,
            (ready && !setup.busy).then_some(Message::SetupContinue)
        ),
        back,
    ]
    .spacing(theme::SPACE_2)
    .wrap()
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn field<'a>(model: &Model, name: &'a str, control: impl Into<El<'a>>) -> El<'a> {
    column![
        label(name, theme::TEXT_BODY, model.tokens.text).font(weight(true)),
        control.into()
    ]
    .spacing(theme::SPACE_1)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn server<'a>(model: &'a Model, setup: &'a Setup) -> El<'a> {
    let lang = model.lang;
    column![
        section(model, tr::setup_server(lang)),
        muted(model, tr::setup_server_detail(lang)),
        field(
            model,
            tr::server_address(lang),
            input(
                model,
                "https://backup.example.org/bakkit",
                &setup.server_url,
                Message::SetupServer
            )
            .on_submit(Message::SetupContinue),
        ),
        field(
            model,
            tr::alias(lang),
            input(
                model,
                tr::alias_placeholder(lang),
                &setup.alias,
                Message::SetupAlias
            )
            .on_submit(Message::SetupContinue),
        ),
        muted(model, tr::alias_detail(lang)),
        buttons(
            model,
            setup,
            tr::continue_(lang),
            !setup.server_url.trim().is_empty()
        ),
    ]
    .spacing(theme::SPACE_3)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn show_words<'a>(
    model: &'a Model,
    setup: &'a Setup,
    words: &'a [String],
    written_down: bool,
    copied: bool,
) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    // Large and numbered; never translated, whatever the language.
    let mut grid = row![].spacing(theme::SPACE_2);
    for (index, word) in words.iter().enumerate() {
        grid = grid.push(
            container(
                row![
                    label(
                        format!("{}.", index + 1),
                        theme::TEXT_BODY,
                        tokens.text_secondary
                    )
                    .width(28)
                    .align_x(Alignment::End),
                    label(word.as_str(), theme::TEXT_SECTION, tokens.text)
                        .font(iced::Font::MONOSPACE),
                ]
                .spacing(theme::SPACE_2)
                .align_y(Alignment::Center),
            )
            .padding([theme::SPACE_2, theme::SPACE_3])
            .width(170)
            .style(move |_| theme::pill(tokens)),
        );
    }
    let mut copy = column![plain_button(
        tokens,
        tr::words_copy(lang),
        Kind::Secondary,
        Some(Message::SetupCopyWords)
    )]
    .spacing(theme::SPACE_2);
    if copied {
        copy = copy.push(muted(model, tr::words_copied(lang)));
    }
    column![
        section(model, tr::words_title(lang)),
        body(model, tr::words_explained(lang)),
        grid.wrap().vertical_spacing(theme::SPACE_2),
        copy,
        muted(model, tr::words_keep(lang)),
        tick(
            model,
            written_down,
            tr::words_written(lang),
            Message::SetupWrittenDown
        ),
        buttons(model, setup, tr::continue_(lang), written_down),
    ]
    .spacing(theme::SPACE_4)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn confirm_words<'a>(
    model: &'a Model,
    setup: &'a Setup,
    positions: &'a [usize; 3],
    answers: &'a [String; 3],
) -> El<'a> {
    let lang = model.lang;
    let mut fields = column![].spacing(theme::SPACE_3);
    for (slot, position) in positions.iter().enumerate() {
        fields = fields.push(field(
            model,
            "",
            column![
                label(
                    tr::word_number(lang, position + 1),
                    theme::TEXT_BODY,
                    model.tokens.text
                )
                .font(weight(true)),
                input(
                    model,
                    "",
                    &answers[slot],
                    move |value| Message::SetupAnswer(slot, value)
                )
                .on_submit(Message::SetupContinue)
                .width(260),
            ]
            .spacing(theme::SPACE_1),
        ));
    }
    column![
        section(model, tr::confirm_title(lang)),
        muted(model, tr::confirm_detail(lang)),
        fields,
        buttons(
            model,
            setup,
            tr::create_storage(lang),
            answers.iter().all(|answer| !answer.trim().is_empty())
        ),
    ]
    .spacing(theme::SPACE_3)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn enter_words<'a>(model: &'a Model, setup: &'a Setup, words: &'a str) -> El<'a> {
    let lang = model.lang;
    column![
        section(model, tr::recover_title(lang)),
        body(model, tr::recover_detail(lang)),
        input(
            model,
            tr::words_placeholder(lang),
            words,
            Message::SetupWords
        )
        .on_submit(Message::SetupContinue)
        .secure(true),
        muted(model, tr::recover_local(lang)),
        buttons(
            model,
            setup,
            tr::connect_button(lang),
            !words.trim().is_empty()
        ),
    ]
    .spacing(theme::SPACE_3)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn occupied(model: &Model) -> El<'_> {
    let lang = model.lang;
    let tokens = model.tokens;
    column![
        section(model, tr::occupied_title(lang)),
        body(model, tr::occupied_detail(lang)),
        row![
            plain_button(
                tokens,
                tr::recover_button(lang),
                Kind::Primary,
                Some(Message::SetupRecoverInstead)
            ),
            plain_button(
                tokens,
                tr::back(lang),
                Kind::Secondary,
                Some(Message::SetupBack)
            ),
        ]
        .spacing(theme::SPACE_2)
        .wrap(),
    ]
    .spacing(theme::SPACE_3)
    .into()
}
