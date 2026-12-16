// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings: the connection, the backup's switch, the server's policy
//! (shown, not changed here), what to do when a device is lost, looks,
//! and Quit. Library names and key formats stay out of it.

use bakkit_agent::agent::AgentState;
use bakkit_protocol::AccountState;
use iced::widget::{column, row};

use super::{
    El, Kind, action_button, body, card, choice, label, muted, name_label, plain_button, section,
    title, weight,
};
use crate::facts::Action;
use crate::model::{LangChoice, Message, Model, Purpose, Screen, ThemeChoice};
use crate::text as tr;
use crate::theme;

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(super) fn view(model: &Model) -> El<'_> {
    column![
        title(model, tr::screen(model.lang, Screen::Settings)),
        connection(model),
        backup(model),
        policy(model),
        security(model),
        appearance(model),
        about(model),
    ]
    .spacing(theme::SPACE_4)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn fact<'a>(model: &Model, name: &'a str, value: &str) -> El<'a> {
    column![
        label(name, theme::TEXT_SMALL, model.tokens.text_secondary),
        name_label(value, theme::TEXT_BODY, model.tokens.text),
    ]
    .spacing(2)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn connection(model: &Model) -> El<'_> {
    let lang = model.lang;
    let status = &model.status;
    let mut content = column![section(model, tr::connection(lang))].spacing(theme::SPACE_3);
    match &status.server_url {
        Some(server) => {
            let alias = status.alias.as_deref().filter(|alias| !alias.is_empty());
            content = content
                .push(fact(model, tr::server(lang), server))
                .push(fact(
                    model,
                    tr::account(lang),
                    alias.unwrap_or(tr::footer_default_account(lang)),
                ))
                .push(muted(model, tr::reconnect_detail(lang)))
                .push(action_button(model, Action::RecoverAccess, Kind::Secondary));
        }
        None => {
            content = content
                .push(muted(model, tr::not_set_up_detail(lang)))
                .push(action_button(model, Action::SetUp, Kind::Primary));
        }
    }
    card(model.tokens, content)
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn backup(model: &Model) -> El<'_> {
    let lang = model.lang;
    let tokens = model.tokens;
    let paused = model.status.state == AgentState::Paused;
    let starts = model.start_at_login == Some(true);
    let switch = if paused {
        plain_button(
            tokens,
            tr::action(lang, Action::Resume),
            Kind::Primary,
            (!model.busy).then_some(Message::Resume),
        )
    } else {
        plain_button(
            tokens,
            tr::pause(lang),
            Kind::Secondary,
            (!model.busy).then_some(Message::Pause),
        )
    };
    card(
        tokens,
        column![
            section(model, tr::backup(lang)),
            muted(model, tr::backup_detail(lang)),
            row![
                switch,
                action_button(model, Action::BackUpNow, Kind::Secondary)
            ]
            .spacing(theme::SPACE_2)
            .wrap(),
            muted(
                model,
                tr::spool_use(lang, model.status.spool_bytes, model.status.spool_budget)
            ),
            muted(
                model,
                if starts {
                    tr::starts_at_login(lang)
                } else {
                    tr::starts_when_opened(lang)
                }
            ),
            plain_button(
                tokens,
                if starts {
                    tr::stop_starting_at_login(lang)
                } else {
                    tr::start_at_login(lang)
                },
                Kind::Secondary,
                model
                    .start_at_login_asked
                    .is_none()
                    .then_some(Message::StartAtLogin(!starts)),
            ),
        ]
        .spacing(theme::SPACE_3),
    )
}

/// The server's rules, read-only. The two periods are different things
/// and are shown apart: how long history is kept, and how long a removal
/// that was asked for can still be taken back.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn policy(model: &Model) -> El<'_> {
    let lang = model.lang;
    let mut content = column![
        section(model, tr::policy(lang)),
        muted(model, tr::policy_read_only(lang)),
    ]
    .spacing(theme::SPACE_3);
    match &model.lifecycle {
        Some(lifecycle) => {
            let policy = &lifecycle.policy;
            content = content
                .push(fact(
                    model,
                    tr::deletion_protection(lang),
                    &tr::deletion_protection_value(lang, policy.deletion_protection_days),
                ))
                .push(fact(
                    model,
                    tr::history(lang),
                    &tr::retention(lang, &policy.retention),
                ));
            if lifecycle.removal_suspended {
                content = content.push(body(model, tr::removal_suspended(lang)));
            }
        }
        None => content = content.push(muted(model, tr::policy_unknown(lang))),
    }
    card(model.tokens, content)
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn security(model: &Model) -> El<'_> {
    let lang = model.lang;
    let tokens = model.tokens;
    let closing = model.status.state == AgentState::ClosurePending
        || model
            .lifecycle
            .as_ref()
            .is_some_and(|lifecycle| lifecycle.account_state == AccountState::ClosurePending);
    let mut content = column![
        section(model, tr::security(lang)),
        body(model, tr::words_explained(lang)),
        muted(model, tr::lost_device(lang)),
    ]
    .spacing(theme::SPACE_3);
    if model.status.server_url.is_some() {
        content = content
            .push(label(tr::close_account(lang), theme::TEXT_BODY, tokens.text).font(weight(true)));
        if closing {
            content = content
                .push(muted(model, tr::closing_detail(lang)))
                .push(plain_button(
                    tokens,
                    tr::cancel_closure(lang),
                    Kind::Primary,
                    Some(Message::AskWords(Purpose::CancelClosure)),
                ));
        } else {
            content = content
                .push(muted(model, tr::close_account_detail(lang)))
                .push(plain_button(
                    tokens,
                    tr::close_account_button(lang),
                    Kind::Destructive,
                    Some(Message::AskWords(Purpose::CloseAccount)),
                ));
        }
    }
    card(tokens, content)
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn appearance(model: &Model) -> El<'_> {
    let lang = model.lang;
    card(
        model.tokens,
        column![
            section(model, tr::appearance(lang)),
            muted(model, tr::theme_label(lang)),
            choice(
                model,
                &[
                    (ThemeChoice::System, tr::follow_system(lang)),
                    (ThemeChoice::Light, tr::light(lang)),
                    (ThemeChoice::Dark, tr::dark(lang)),
                ],
                model.theme_choice,
                Message::Theme,
            ),
            muted(model, tr::language_label(lang)),
            choice(
                model,
                &[
                    (LangChoice::System, tr::follow_system(lang)),
                    (LangChoice::English, "English"),
                    (LangChoice::Czech, "Čeština"),
                ],
                model.lang_choice,
                Message::Language,
            ),
        ]
        .spacing(theme::SPACE_3),
    )
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn about(model: &Model) -> El<'_> {
    let lang = model.lang;
    card(
        model.tokens,
        column![
            section(model, tr::about(lang)),
            body(model, format!("Bakkit {}", model.version)),
            muted(model, tr::about_detail(lang)),
            muted(model, tr::source_code(lang)),
            muted(model, tr::quit_detail(lang)),
            plain_button(
                model.tokens,
                tr::quit(lang),
                Kind::Secondary,
                Some(Message::AskQuit)
            ),
        ]
        .spacing(theme::SPACE_3),
    )
}
