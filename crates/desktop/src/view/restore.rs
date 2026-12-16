// SPDX-License-Identifier: AGPL-3.0-or-later
//! Restore: what the server has, folder by folder, with every version of
//! a file; restoring to a new place; and the versions that wait to be
//! removed, each with the earliest time that can happen and the way to
//! take it back.
//!
//! Nothing here is shown as done before the server said so, and "may be
//! removed after" is never worded as "removed".

use std::collections::BTreeMap;

use iced::widget::{Space, column, row};
use iced::{Alignment, Length};

use super::{
    El, Kind, body, card, choice, input, label, muted, name_label, plain_button, pressable,
    section, status_line, tick, title, weight, wrap_row,
};
use crate::icons::{Icon, icon};
use crate::model::{
    BackedUpFile, Backups, Keeping, Message, Model, Purpose, RestoreTab, Screen, Version,
    VersionWhat,
};
use crate::text as tr;
use crate::theme::{self, Tone};

/// Why the backups cannot be read with the device's key, and the way
/// to read them with the recovery words.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn unlock(model: &Model) -> El<'_> {
    column![
        body(model, tr::unlock_detail(model.lang)),
        plain_button(
            model.tokens,
            tr::unlock_button(model.lang),
            Kind::Primary,
            Some(Message::AskWords(Purpose::Unlock))
        ),
    ]
    .spacing(theme::SPACE_3)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(super) fn view(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let state = &model.restore;
    let mut page = column![title(model, tr::screen(lang, Screen::Restore))].spacing(theme::SPACE_4);
    let Some(backups) = &state.backups else {
        let content: El<'_> = if state.loading {
            status_line(
                tokens,
                Icon::Sync,
                Tone::Working,
                tr::reading_server(lang).to_owned(),
                theme::TEXT_BODY,
            )
        } else if state.needs_words {
            unlock(model)
        } else {
            // Reading opens the device's keys; the window leaves the
            // keyring alone until the agent has its answer.
            let readable = model.status.keys_open;
            let mut content = column![].spacing(theme::SPACE_3);
            if let Some(error) = &state.error {
                content = content.push(status_line(
                    tokens,
                    Icon::Problem,
                    Tone::Bad,
                    tr::cannot_read_server(lang).to_owned(),
                    theme::TEXT_BODY,
                ));
                content = content.push(muted(model, error.as_str()));
            } else if readable {
                content = content.push(muted(model, tr::not_read_yet(lang)));
            } else {
                content = content.push(muted(model, tr::keys_shut(lang)));
            }
            content
                .push(plain_button(
                    tokens,
                    tr::read_again(lang),
                    Kind::Primary,
                    readable.then_some(Message::Refresh),
                ))
                .into()
        };
        return page.push(card(tokens, content)).into();
    };

    let pending = pending_versions(backups);
    page = page.push(wrap_row(
        model,
        choice(
            model,
            &[
                (RestoreTab::Files, tr::tab_files(lang)),
                (RestoreTab::Pending, tr::tab_pending(lang)),
            ],
            state.tab,
            Message::RestoreTab,
        ),
        row![
            label(
                tr::as_of(lang, &model.clock, backups.read_at),
                theme::TEXT_SMALL,
                tokens.text_secondary
            ),
            plain_button(
                tokens,
                tr::read_again(lang),
                Kind::Secondary,
                (!state.loading).then_some(Message::Refresh)
            ),
        ]
        .spacing(theme::SPACE_3)
        .align_y(Alignment::Center)
        .into(),
    ));
    if let Some(error) = &state.error {
        page = page.push(card(
            tokens,
            status_line(
                tokens,
                Icon::Problem,
                Tone::Bad,
                error.clone(),
                theme::TEXT_BODY,
            ),
        ));
    }
    if state.needs_words {
        // The list is as it was read while the device's key was taken;
        // nothing of it can be fetched until the words open it.
        page = page.push(card(tokens, unlock(model)));
    }
    match state.tab {
        RestoreTab::Files => {
            page = page.push(files(model, backups));
            if let Some(file) = state
                .open_file
                .and_then(|index| Some((index, backups.files.get(index)?)))
            {
                page = page.push(versions(model, file.0, file.1));
            }
            page = page.push(destination(model, true));
        }
        // A version that waits to be removed is restored from here too:
        // where to, and what came of it, belong on this tab as well.
        RestoreTab::Pending => {
            page = page.push(pending_list(model, backups, &pending));
            if !pending.is_empty() {
                page = page.push(destination(model, false));
            }
        }
    }
    page.into()
}

/// (file index, version index) of every version that waits to be removed.
fn pending_versions(backups: &Backups) -> Vec<(usize, usize)> {
    let mut pending = Vec::new();
    for (file_index, file) in backups.files.iter().enumerate() {
        for (version_index, version) in file.versions.iter().enumerate() {
            if matches!(
                version.keeping,
                Keeping::Pending { .. } | Keeping::BeingRemoved
            ) {
                pending.push((file_index, version_index));
            }
        }
    }
    pending
}

fn full_path(backups: &Backups, file: &BackedUpFile) -> String {
    let root = backups.roots.get(file.root).map_or("", String::as_str);
    format!("{root}/{}", file.path)
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn files<'a>(model: &'a Model, backups: &'a Backups) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    let state = &model.restore;
    let mut content = column![].spacing(theme::SPACE_3);
    if backups.files.is_empty() {
        return card(tokens, muted(model, tr::nothing_backed_up(lang)));
    }
    if backups.roots.len() > 1 {
        let mut roots = row![].spacing(theme::SPACE_2);
        for (index, root) in backups.roots.iter().enumerate() {
            let chosen = index == state.root;
            roots = roots.push(pressable(
                tokens,
                iced::widget::button(
                    name_label(root, theme::TEXT_BODY, tokens.text).font(weight(chosen)),
                )
                .padding([8.0, theme::SPACE_3])
                .style(move |_, status| theme::quiet(tokens, chosen, status)),
                Some(Message::RestoreRoot(index)),
            ));
        }
        content = content.push(roots.wrap());
    }

    // Breadcrumbs: the root, then each folder on the way down.
    let mut crumbs = row![plain_button(
        tokens,
        super::safe(backups.roots.get(state.root).map_or("", String::as_str)),
        Kind::Link,
        Some(Message::RestoreFolder(String::new())),
    )]
    .spacing(theme::SPACE_1)
    .align_y(Alignment::Center);
    let mut walked = String::new();
    for part in state.folder.split('/').filter(|part| !part.is_empty()) {
        if !walked.is_empty() {
            walked.push('/');
        }
        walked.push_str(part);
        crumbs = crumbs
            .push(icon(Icon::Chevron, 14.0, tokens.text_secondary))
            .push(plain_button(
                tokens,
                super::safe(part),
                Kind::Link,
                Some(Message::RestoreFolder(walked.clone())),
            ));
    }
    content = content.push(crumbs.wrap());

    content = content.push(
        row![
            input(
                model,
                tr::search_placeholder(lang),
                &state.search,
                Message::RestoreSearch
            )
            .width(Length::Fill),
            tick(
                model,
                state.show_deleted,
                tr::show_deleted(lang),
                Message::RestoreShowDeleted
            ),
        ]
        .spacing(theme::SPACE_3)
        .align_y(Alignment::Center)
        .wrap(),
    );

    let searching = !state.search.trim().is_empty();
    let needle = state.search.trim().to_lowercase();
    let prefix = if state.folder.is_empty() {
        String::new()
    } else {
        format!("{}/", state.folder)
    };
    let mut folders: BTreeMap<&str, u64> = BTreeMap::new();
    let mut listed = Vec::new();
    for (index, file) in backups.files.iter().enumerate() {
        if file.root != state.root || (file.deleted() && !state.show_deleted) {
            continue;
        }
        if searching {
            if file.path.to_lowercase().contains(&needle) {
                listed.push(index);
            }
            continue;
        }
        let Some(below) = file.path.strip_prefix(&prefix) else {
            continue;
        };
        match below.split_once('/') {
            Some((folder, _)) => *folders.entry(folder).or_default() += 1,
            None => listed.push(index),
        }
    }
    listed.sort_by(|a, b| backups.files[*a].path.cmp(&backups.files[*b].path));

    if folders.is_empty() && listed.is_empty() {
        content = content.push(muted(
            model,
            if searching {
                tr::nothing_found(lang)
            } else {
                tr::folder_empty(lang)
            },
        ));
    }
    for (folder, count) in folders {
        let path = format!("{prefix}{folder}");
        content = content.push(pressable(
            tokens,
            iced::widget::button(
                row![
                    icon(Icon::Folder, 18.0, tokens.text_secondary),
                    name_label(folder, theme::TEXT_BODY, tokens.text).width(Length::Fill),
                    label(
                        tr::files(lang, count),
                        theme::TEXT_SMALL,
                        tokens.text_secondary
                    ),
                ]
                .spacing(theme::SPACE_3)
                .align_y(Alignment::Center),
            )
            .padding([9.0, theme::SPACE_3])
            .width(Length::Fill)
            .style(move |_, status| theme::quiet(tokens, false, status)),
            Some(Message::RestoreFolder(path)),
        ));
    }
    for index in listed {
        content = content.push(file_row(model, backups, index, searching));
    }
    card(tokens, content)
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn file_row<'a>(model: &'a Model, backups: &'a Backups, index: usize, whole_path: bool) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    let state = &model.restore;
    let file = &backups.files[index];
    let name = if whole_path {
        file.path.as_str()
    } else {
        file.path.rsplit('/').next().unwrap_or(&file.path)
    };
    let latest = file.versions.first();
    let restorable = file
        .versions
        .iter()
        .any(|version| matches!(version.what, VersionWhat::Content { .. }));
    let open = state.open_file == Some(index);
    let mut facts = Vec::new();
    match latest.map(|version| &version.what) {
        Some(VersionWhat::Content { size, link }) => {
            facts.push(if *link {
                tr::link(lang).to_owned()
            } else {
                tr::bytes(lang, *size)
            });
        }
        Some(VersionWhat::Deleted) => facts.push(tr::deleted_on_device(lang).to_owned()),
        Some(VersionWhat::Unreadable) => facts.push(tr::unreadable(lang).to_owned()),
        None => {}
    }
    if let Some(at) = latest.and_then(|version| version.received_at) {
        facts.push(tr::date_time(lang, &model.clock, at));
    }
    facts.push(tr::versions(lang, file.versions.len() as u64));
    let details = pressable(
        tokens,
        iced::widget::button(
            row![
                icon(Icon::File, 18.0, tokens.text_secondary),
                column![
                    name_label(name, theme::TEXT_BODY, tokens.text).font(weight(open)),
                    label(facts.join(" · "), theme::TEXT_SMALL, tokens.text_secondary),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(theme::SPACE_3)
            .align_y(Alignment::Center),
        )
        .padding([7.0, theme::SPACE_3])
        .width(Length::Fill)
        .style(move |_, status| theme::quiet(tokens, open, status)),
        Some(Message::RestoreOpenFile((!open).then_some(index))),
    );
    let select: El<'a> = if restorable {
        tick(model, state.selected.contains(&index), "", move |on| {
            Message::RestoreSelect(index, on)
        })
    } else {
        Space::new().width(26).into()
    };
    row![select, details]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center)
        .into()
}

fn keeping_line<'a>(model: &Model, version: &Version) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    match version.keeping {
        Keeping::Kept => label(tr::kept(lang), theme::TEXT_SMALL, tokens.text_secondary).into(),
        Keeping::Held => status_line(
            tokens,
            Icon::Lock,
            Tone::Neutral,
            tr::held(lang).to_owned(),
            theme::TEXT_SMALL,
        ),
        Keeping::BeingRemoved => status_line(
            tokens,
            Icon::Problem,
            Tone::Bad,
            tr::being_removed(lang).to_owned(),
            theme::TEXT_SMALL,
        ),
        Keeping::Pending { not_before, .. } => status_line(
            tokens,
            Icon::Clock,
            Tone::Attention,
            tr::pending_not_before(lang, &model.clock, not_before),
            theme::TEXT_SMALL,
        ),
    }
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn version_buttons<'a>(
    model: &Model,
    backups_path: String,
    file: usize,
    index: usize,
    version: &Version,
) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    let ask = |purpose: Purpose| Some(Message::AskWords(purpose));
    let id = version.version_id.clone();
    let mut buttons = row![].spacing(theme::SPACE_2);
    if matches!(version.what, VersionWhat::Content { .. })
        && version.keeping != Keeping::BeingRemoved
    {
        buttons = buttons.push(plain_button(
            tokens,
            tr::restore_this(lang),
            Kind::Secondary,
            (!model.restore.restoring).then_some(Message::RestoreVersion {
                file,
                version: index,
            }),
        ));
    }
    buttons = match version.keeping {
        Keeping::Kept => buttons.push(plain_button(
            tokens,
            tr::remove_version_button(lang),
            Kind::Destructive,
            ask(Purpose::RemoveVersion {
                version_id: id,
                path: backups_path,
            }),
        )),
        Keeping::Pending { .. } => buttons.push(plain_button(
            tokens,
            tr::recall_button(lang),
            Kind::Primary,
            ask(Purpose::Recall {
                version_id: id,
                path: backups_path,
            }),
        )),
        Keeping::Held => buttons.push(plain_button(
            tokens,
            tr::release_button(lang),
            Kind::Secondary,
            ask(Purpose::ReleaseHold {
                version_id: id,
                path: backups_path,
            }),
        )),
        Keeping::BeingRemoved => buttons,
    };
    buttons.wrap().into()
}

fn what_line(model: &Model, version: &Version) -> String {
    let lang = model.lang;
    let when = version.received_at.map_or_else(
        || tr::unknown_time(lang).to_owned(),
        |at| tr::date_time(lang, &model.clock, at),
    );
    let what = match &version.what {
        VersionWhat::Content { link: true, .. } => tr::link(lang).to_owned(),
        VersionWhat::Content { size, .. } => tr::bytes(lang, *size),
        VersionWhat::Deleted => tr::deleted_on_device(lang).to_owned(),
        VersionWhat::Unreadable => tr::unreadable(lang).to_owned(),
    };
    format!("{when} · {what}")
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn versions<'a>(model: &'a Model, index: usize, file: &'a BackedUpFile) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    let backups = model
        .restore
        .backups
        .as_ref()
        .expect("a file is open in backups that were read");
    let path = full_path(backups, file);
    let mut content = column![
        section(model, tr::versions_of(lang)),
        name_label(&path, theme::TEXT_BODY, tokens.text_secondary),
    ]
    .spacing(theme::SPACE_3);
    for (version_index, version) in file.versions.iter().enumerate() {
        let words = column![
            label(what_line(model, version), theme::TEXT_BODY, tokens.text)
                .font(weight(version_index == 0)),
            keeping_line(model, version),
        ]
        .spacing(2);
        content = content.push(wrap_row(
            model,
            words.into(),
            version_buttons(model, path.clone(), index, version_index, version),
        ));
    }
    card(tokens, content)
}

/// Where restored files go and what the last restore did. `selection`:
/// with the button for the files ticked in the list.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn destination(model: &Model, selection: bool) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let state = &model.restore;
    let count = state.selected.len() as u64;
    let ready = count > 0 && !state.restoring && !state.destination.trim().is_empty();
    let mut content = column![
        section(model, tr::restore_to(lang)),
        muted(model, tr::restore_rule(lang)),
        row![
            input(
                model,
                tr::path_placeholder(lang),
                &state.destination,
                Message::RestoreDestination
            )
            .width(Length::Fill),
            plain_button(
                tokens,
                tr::choose_folder(lang),
                Kind::Secondary,
                (!state.restoring).then_some(Message::ChooseDestination)
            ),
        ]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center),
    ]
    .spacing(theme::SPACE_3);
    if selection {
        content = content.push(plain_button(
            tokens,
            if state.restoring {
                tr::restoring(lang).to_owned()
            } else {
                tr::restore_selected(lang, count)
            },
            Kind::Primary,
            ready.then_some(Message::RestoreSelected),
        ));
    } else if state.restoring {
        content = content.push(muted(model, tr::restoring(lang)));
    }
    if let Some((tone, lines)) = &state.report {
        let mark = if *tone == Tone::Good {
            Icon::Check
        } else {
            Icon::Warning
        };
        let mut lines = lines.iter();
        if let Some(first) = lines.next() {
            content = content.push(status_line(
                tokens,
                mark,
                *tone,
                first.clone(),
                theme::TEXT_BODY,
            ));
        }
        for line in lines {
            content = content.push(name_label(line, theme::TEXT_BODY, tokens.text));
        }
    }
    card(tokens, content)
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn pending_list<'a>(model: &'a Model, backups: &'a Backups, pending: &[(usize, usize)]) -> El<'a> {
    let tokens = model.tokens;
    let lang = model.lang;
    let mut content = column![
        section(model, tr::tab_pending(lang)),
        muted(model, tr::pending_rule(lang)),
    ]
    .spacing(theme::SPACE_4);
    if pending.is_empty() {
        content = content.push(muted(model, tr::nothing_pending(lang)));
    }
    for &(file_index, version_index) in pending {
        let file = &backups.files[file_index];
        let version = &file.versions[version_index];
        let path = full_path(backups, file);
        let mut words = column![
            name_label(&path, theme::TEXT_BODY, tokens.text).font(weight(true)),
            label(
                what_line(model, version),
                theme::TEXT_SMALL,
                tokens.text_secondary
            ),
        ]
        .spacing(2);
        if let Keeping::Pending {
            not_before,
            reason,
            requested_at,
        } = version.keeping
        {
            words = words.push(label(
                tr::reason(lang, reason),
                theme::TEXT_BODY,
                tokens.text,
            ));
            if let Some(at) = requested_at {
                words = words.push(label(
                    tr::requested_at(lang, &model.clock, at),
                    theme::TEXT_SMALL,
                    tokens.text_secondary,
                ));
            }
            words = words.push(keeping_line(model, version));
            if let Some(at) = not_before {
                words = words.push(label(
                    tr::remaining(lang, &model.clock, at),
                    theme::TEXT_SMALL,
                    tokens.text_secondary,
                ));
            }
        } else {
            words = words.push(keeping_line(model, version));
        }
        content = content.push(wrap_row(
            model,
            words.into(),
            version_buttons(model, path, file_index, version_index, version),
        ));
    }
    card(tokens, content)
}
