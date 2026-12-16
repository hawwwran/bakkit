// SPDX-License-Identifier: AGPL-3.0-or-later
//! Folders: which folders are backed up, whether each can be read, and
//! adding or removing one. Removing a folder here stops backing it up;
//! it removes nothing from the backups, and the screen says so.

use iced::widget::{column, row};
use iced::{Alignment, Length};

use super::{
    El, Kind, card, input, muted, name_label, plain_button, section, status_line, title, weight,
    wrap_row,
};
use crate::facts;
use crate::model::{Message, Model, Screen};
use crate::text as tr;
use crate::theme;

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(super) fn view(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let set_up = model.status.server_url.is_some();
    let mut list = column![section(model, tr::folders_selected(lang))].spacing(theme::SPACE_4);
    if model.status.roots.is_empty() {
        list = list.push(muted(model, tr::no_folder_detail(lang)));
    }
    for root in &model.status.roots {
        let line = facts::root_line(lang, root);
        let mut words = column![
            name_label(&root.path, theme::TEXT_BODY, tokens.text).font(weight(true)),
            status_line(tokens, line.icon, line.tone, line.state, theme::TEXT_BODY),
        ]
        .spacing(theme::SPACE_1)
        .width(Length::Fill);
        if let Some(detail) = line.detail {
            words = words.push(name_label(&detail, theme::TEXT_BODY, tokens.text_secondary));
        }
        let mut buttons = row![].spacing(theme::SPACE_2);
        if root.unavailable.is_some() {
            buttons = buttons.push(plain_button(
                tokens,
                tr::folder_is_empty(lang),
                Kind::Secondary,
                (!model.busy).then(|| Message::AskConfirmEmpty(root.path.clone())),
            ));
        }
        buttons = buttons.push(plain_button(
            tokens,
            tr::stop_backing_up(lang),
            Kind::Secondary,
            (!model.busy).then(|| Message::AskRemoveFolder(root.path.clone())),
        ));
        list = list.push(wrap_row(model, words.into(), buttons.wrap().into()));
    }

    let typed = model.folder_input.trim();
    let add = column![
        section(model, tr::add_folder(lang)),
        muted(model, tr::add_folder_detail(lang)),
        plain_button(
            tokens,
            tr::choose_folder(lang),
            Kind::Primary,
            (set_up && !model.busy).then_some(Message::ChooseFolder),
        ),
        muted(model, tr::or_type_path(lang)),
        row![
            input(
                model,
                tr::path_placeholder(lang),
                &model.folder_input,
                Message::FolderInput
            )
            .on_submit(Message::AddTypedFolder)
            .width(Length::Fill),
            plain_button(
                tokens,
                tr::add(lang),
                Kind::Secondary,
                (set_up && !model.busy && !typed.is_empty()).then_some(Message::AddTypedFolder),
            ),
        ]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center),
        muted(model, tr::overlap_rule(lang)),
    ]
    .spacing(theme::SPACE_3);

    column![
        title(model, tr::screen(lang, Screen::Folders)),
        card(tokens, list),
        card(tokens, add),
    ]
    .spacing(theme::SPACE_4)
    .into()
}
