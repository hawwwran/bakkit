// SPDX-License-Identifier: AGPL-3.0-or-later
//! The window as a function of the model: navigation, the banners every
//! screen carries, the screen itself, and a dialog on top when one is
//! open. Also the few widgets all screens are built from.

mod activity;
mod dialog;
mod folders;
mod overview;
mod restore;
mod settings;
mod setup;

use bakkit_agent::agent::AgentState;
use iced::widget::{Space, button, column, container, row, scrollable, stack, text};
use iced::{Alignment, Color, Element, Font, Length, Padding, font};

use crate::control::{focus_root, inert, press};
use crate::facts::{self, Action, Banner};
use crate::icons::{Icon, icon};
use crate::model::{Message, Model, Screen};
use crate::text as tr;
use crate::theme::{self, Tokens, Tone};

pub(crate) type El<'a> = Element<'a, Message>;

/// Marks a widget with where the code that builds it is, for Tasket's
/// picker in a dev build (feature `tasket`); without the feature it is the
/// widget as it is. A helper that calls it and carries `track_caller` under
/// the feature passes on where the helper is called. Not for a helper with
/// `locate`: inside a `track_caller` function every mark tells its caller.
#[cfg(feature = "tasket")]
pub(crate) use tasket_probe::here;

#[cfg(not(feature = "tasket"))]
pub(crate) fn here<'a>(content: impl Into<El<'a>>) -> El<'a> {
    content.into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub fn view(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let wide = model.width >= theme::WIDE;
    let page: El<'_> = if let Some(setup) = &model.setup {
        scrollable(container(setup::view(model, setup)).padding(gutter(wide)))
            .style(move |_, status| theme::scroll(tokens, status))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else if wide {
        row![sidebar(model), content(model, wide)].into()
    } else {
        column![tabs(model), content(model, wide)].into()
    };
    let base = container(page)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| theme::window(tokens));
    // Under a dialog nothing takes a key or the focus, and Escape is the
    // dialog's way out. The page has the same place in the tree with a
    // dialog and without: Iced keeps what a widget remembers (how far a
    // page is scrolled, where a field's cursor is) by that place.
    let open = model.dialog.as_ref();
    let mut layers = stack![inert(base, open.is_some())];
    if let Some(open) = open {
        layers = layers.push(dialog::view(model, open));
    }
    focus_root(layers, open.map(|_| Message::DialogCancel)).into()
}

/// A button that the keyboard reaches too. Without a message it is
/// shown disabled, still readable, and Tab passes it by.
#[cfg_attr(feature = "tasket", track_caller)]
pub(crate) fn pressable<'a>(
    tokens: Tokens,
    shown: iced::widget::Button<'a, Message>,
    message: Option<Message>,
) -> El<'a> {
    here(press(
        shown.on_press_maybe(message.clone()),
        message,
        tokens.accent,
        theme::RADIUS_CONTROL,
    ))
}

/// A box to tick, with its words.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(crate) fn tick<'a>(
    model: &Model,
    ticked: bool,
    words: &'a str,
    on_toggle: impl Fn(bool) -> Message,
) -> El<'a> {
    let tokens = model.tokens;
    let mark: El<'a> = if ticked {
        icon(Icon::Check, 14.0, tokens.on_accent)
    } else {
        Space::new().width(14).height(14).into()
    };
    let square = container(mark)
        .padding(2)
        .style(move |_| theme::tick_box(tokens, ticked));
    let mut entry = row![square]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center);
    if !words.is_empty() {
        entry = entry.push(label(words, theme::TEXT_BODY, tokens.text));
    }
    pressable(
        tokens,
        button(entry)
            .padding([6.0, theme::SPACE_1])
            .style(move |_, status| theme::quiet(tokens, false, status)),
        Some(on_toggle(!ticked)),
    )
}

fn gutter(wide: bool) -> f32 {
    if wide { theme::SPACE_6 } else { theme::SPACE_4 }
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn content(model: &Model, wide: bool) -> El<'_> {
    let tokens = model.tokens;
    let mut page = column![].spacing(theme::SPACE_4).width(Length::Fill);
    if let Some((tone, message)) = &model.notice {
        page = page.push(notice(model, *tone, message));
    }
    let headline_action = facts::headline(model.lang, &model.clock, &model.status).action;
    let mut banners = column![].spacing(theme::SPACE_4);
    for shown in facts::banners(
        model.lang,
        &model.clock,
        &model.status,
        model.lifecycle.as_ref(),
    ) {
        // The Restore screen lists the pending versions itself, and the
        // Overview's first card already says what its headline says.
        let said_already = match model.screen {
            Screen::Restore => shown.action == Action::ReviewPending,
            Screen::Overview => headline_action == Some(shown.action),
            _ => false,
        };
        if !said_already {
            banners = banners.push(banner(model, shown));
        }
    }
    page = match model.screen {
        // The state of the backup comes first on its own screen: a
        // banner about something else does not push it out of sight.
        Screen::Overview => page.push(overview::view(model, banners.into())),
        Screen::Folders => page.push(banners).push(folders::view(model)),
        Screen::Restore => page.push(banners).push(restore::view(model)),
        Screen::Activity => page.push(banners).push(activity::view(model)),
        Screen::Settings => page.push(banners).push(settings::view(model)),
    };
    if !wide {
        // Below the content and not beside it: a small window keeps its
        // height for the screen.
        page = page.push(footer(model));
    }
    scrollable(container(page).padding(gutter(wide)).max_width(980))
        .style(move |_, status| theme::scroll(tokens, status))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn screen_icon(screen: Screen) -> Icon {
    match screen {
        Screen::Overview => Icon::Shield,
        Screen::Folders => Icon::Folder,
        Screen::Restore => Icon::Restore,
        Screen::Activity => Icon::List,
        Screen::Settings => Icon::Sliders,
    }
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn nav_entry(model: &Model, screen: Screen, wide: bool) -> El<'_> {
    let tokens = model.tokens;
    let selected = model.screen == screen;
    let name = label(
        tr::screen(model.lang, screen),
        theme::TEXT_BODY,
        tokens.text,
    )
    .font(weight(selected));
    let entry = row![icon(screen_icon(screen), 18.0, tokens.text), name]
        .spacing(theme::SPACE_2)
        .align_y(Alignment::Center);
    pressable(
        tokens,
        button(entry)
            .padding([9.0, theme::SPACE_3])
            .width(if wide { Length::Fill } else { Length::Shrink })
            .style(move |_, status| theme::quiet(tokens, selected, status)),
        Some(Message::Go(screen)),
    )
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn sidebar(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let mut entries = column![
        container(label("Bakkit", theme::TEXT_SECTION, tokens.text).font(weight(true)))
            .padding([theme::SPACE_2, theme::SPACE_3]),
    ]
    .spacing(theme::SPACE_1);
    for screen in Screen::ALL {
        entries = entries.push(nav_entry(model, screen, true));
    }
    container(
        column![entries, Space::new().height(Length::Fill), footer(model)].spacing(theme::SPACE_3),
    )
    .padding(theme::SPACE_3)
    .width(theme::SIDEBAR_WIDTH)
    .height(Length::Fill)
    .style(move |_| theme::sidebar(tokens))
    .into()
}

/// The navigation of a narrow window: a row that scrolls sideways when
/// it does not fit, so that no entry is ever cut off.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn tabs(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let mut entries = row![].spacing(theme::SPACE_1);
    for screen in Screen::ALL {
        entries = entries.push(nav_entry(model, screen, false));
    }
    container(
        scrollable(entries)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(4).scroller_width(4),
            ))
            .style(move |_, status| theme::scroll(tokens, status)),
    )
    .padding(theme::SPACE_2)
    .width(Length::Fill)
    .style(move |_| theme::sidebar(tokens))
    .into()
}

/// Which account on which server, and whether the server answers.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn footer(model: &Model) -> El<'_> {
    let tokens = model.tokens;
    let lang = model.lang;
    let status = &model.status;
    let Some(server) = &status.server_url else {
        return container(label(
            tr::footer_not_set_up(lang),
            theme::TEXT_SMALL,
            tokens.text_secondary,
        ))
        .padding(theme::SPACE_2)
        .into();
    };
    let (tone, mark, word) = match status.state {
        AgentState::Offline => (Tone::Attention, Icon::Offline, tr::footer_offline(lang)),
        AgentState::Locked => (Tone::Attention, Icon::Lock, tr::footer_locked(lang)),
        AgentState::AccessRevoked | AgentState::ClosurePending => {
            (Tone::Bad, Icon::Problem, tr::footer_no_access(lang))
        }
        _ => (Tone::Good, Icon::Check, tr::footer_connected(lang)),
    };
    let alias = status.alias.as_deref().filter(|alias| !alias.is_empty());
    let account = alias.map_or_else(|| tr::footer_default_account(lang).to_owned(), safe);
    container(
        column![
            label(account, theme::TEXT_SMALL, tokens.text).font(weight(true)),
            label(safe(server), theme::TEXT_SMALL, tokens.text_secondary)
                .wrapping(text::Wrapping::WordOrGlyph),
            status_line(tokens, mark, tone, word.to_owned(), theme::TEXT_SMALL),
        ]
        .spacing(2),
    )
    .padding(theme::SPACE_2)
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn banner(model: &Model, shown: Banner) -> El<'_> {
    let tokens = model.tokens;
    let words = column![
        label(shown.title, theme::TEXT_BODY, tokens.text).font(weight(true)),
        label(shown.detail, theme::TEXT_BODY, tokens.text),
    ]
    .spacing(theme::SPACE_1)
    .width(Length::Fill);
    let review = action_button(model, shown.action, Kind::Secondary);
    container(wrap_row(
        model,
        row![icon(shown.icon, 22.0, tokens.tone(shown.tone)), words]
            .spacing(theme::SPACE_3)
            .into(),
        review,
    ))
    .padding(theme::SPACE_4)
    .width(Length::Fill)
    .style(move |_| theme::banner(tokens, shown.tone))
    .into()
}

#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
fn notice<'a>(model: &'a Model, tone: Tone, message: &'a str) -> El<'a> {
    let tokens = model.tokens;
    let mark = match tone {
        Tone::Good => Icon::Check,
        Tone::Bad => Icon::Problem,
        Tone::Attention => Icon::Warning,
        Tone::Working => Icon::Sync,
        Tone::Neutral => Icon::Info,
    };
    container(
        row![
            icon(mark, 20.0, tokens.tone(tone)),
            label(message, theme::TEXT_BODY, tokens.text).width(Length::Fill),
            plain_button(
                tokens,
                tr::dismiss(model.lang),
                Kind::Link,
                Some(Message::DismissNotice)
            ),
        ]
        .spacing(theme::SPACE_3)
        .align_y(Alignment::Center),
    )
    .padding([theme::SPACE_3, theme::SPACE_4])
    .width(Length::Fill)
    .style(move |_| theme::banner(tokens, tone))
    .into()
}

/// Two things side by side in a wide window and one below the other in a
/// narrow one, where a row would squeeze the first to nothing.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(crate) fn wrap_row<'a>(model: &Model, first: El<'a>, second: El<'a>) -> El<'a> {
    if model.width >= theme::WIDE {
        row![container(first).width(Length::Fill), second]
            .spacing(theme::SPACE_4)
            .align_y(Alignment::Center)
            .into()
    } else {
        column![first, second].spacing(theme::SPACE_3).into()
    }
}

pub(crate) fn weight(strong: bool) -> Font {
    Font {
        weight: if strong {
            font::Weight::Semibold
        } else {
            font::Weight::Normal
        },
        ..Font::DEFAULT
    }
}

pub(crate) fn label<'a>(
    content: impl text::IntoFragment<'a>,
    size: f32,
    color: Color,
) -> iced::widget::Text<'a> {
    text(content)
        .size(size)
        .color(color)
        .line_height(theme::LINE_HEIGHT)
}

/// A name that comes from a disk or a server, made safe to show: a line
/// break or a direction override in it would let a name pose as another.
pub(crate) fn safe(name: &str) -> String {
    name.chars()
        .map(|character| match character {
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => '\u{FFFD}',
            control if control.is_control() => '\u{FFFD}',
            other => other,
        })
        .collect()
}

/// A path or a file name: any script, and broken inside a word when it
/// has to be, so that 200 characters without a space still fit.
pub(crate) fn name_label<'a>(name: &str, size: f32, color: Color) -> iced::widget::Text<'a> {
    label(safe(name), size, color)
        .shaping(text::Shaping::Advanced)
        .wrapping(text::Wrapping::WordOrGlyph)
}

#[cfg_attr(feature = "tasket", track_caller)]
pub(crate) fn title<'a>(model: &Model, words: &'a str) -> El<'a> {
    here(
        label(words, theme::TEXT_TITLE, model.tokens.text)
            .font(weight(true))
            .line_height(32.0 / 26.0),
    )
}

#[cfg_attr(feature = "tasket", track_caller)]
pub(crate) fn section<'a>(model: &Model, words: impl text::IntoFragment<'a>) -> El<'a> {
    here(
        label(words, theme::TEXT_SECTION, model.tokens.text)
            .font(weight(true))
            .line_height(24.0 / 18.0),
    )
}

#[cfg_attr(feature = "tasket", track_caller)]
pub(crate) fn body<'a>(model: &Model, words: impl text::IntoFragment<'a>) -> El<'a> {
    here(label(words, theme::TEXT_BODY, model.tokens.text))
}

#[cfg_attr(feature = "tasket", track_caller)]
pub(crate) fn muted<'a>(model: &Model, words: impl text::IntoFragment<'a>) -> El<'a> {
    here(label(words, theme::TEXT_BODY, model.tokens.text_secondary))
}

#[cfg_attr(feature = "tasket", track_caller)]
pub(crate) fn card<'a>(tokens: Tokens, content: impl Into<El<'a>>) -> El<'a> {
    here(
        container(content)
            .padding(theme::SPACE_5)
            .width(Length::Fill)
            .style(move |_| theme::card(tokens)),
    )
}

/// An icon and the words it belongs to, in the tone's colour.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(crate) fn status_line<'a>(
    tokens: Tokens,
    mark: Icon,
    tone: Tone,
    words: String,
    size: f32,
) -> El<'a> {
    row![
        icon(mark, size + 4.0, tokens.tone(tone)),
        label(words, size, tokens.tone(tone)).font(weight(true)),
    ]
    .spacing(theme::SPACE_2)
    .align_y(Alignment::Center)
    .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Primary,
    Secondary,
    Destructive,
    Link,
}

/// A button. Without a message it is shown disabled, still readable.
#[cfg_attr(feature = "tasket", track_caller)]
pub(crate) fn plain_button<'a>(
    tokens: Tokens,
    words: impl text::IntoFragment<'a>,
    kind: Kind,
    message: Option<Message>,
) -> El<'a> {
    // 14 px of text at line height 1.45 plus the padding: 40 px for the
    // primary action, 36 for the others.
    let padding = match kind {
        Kind::Primary => Padding::from([10.0, theme::SPACE_4]),
        Kind::Secondary | Kind::Destructive => Padding::from([8.0, theme::SPACE_4]),
        Kind::Link => Padding::from([8.0, 0.0]),
    };
    pressable(
        tokens,
        button(
            text(words)
                .size(theme::TEXT_BODY)
                .line_height(theme::LINE_HEIGHT)
                .font(weight(kind != Kind::Link)),
        )
        .padding(padding)
        .style(move |_, status| match kind {
            Kind::Primary => theme::primary(tokens, status),
            Kind::Secondary => theme::secondary(tokens, status),
            Kind::Destructive => theme::destructive(tokens, status),
            Kind::Link => theme::link(tokens, status),
        }),
        message,
    )
}

#[cfg_attr(feature = "tasket", track_caller)]
pub(crate) fn action_button<'a>(model: &Model, action: Action, kind: Kind) -> El<'a> {
    plain_button(
        model.tokens,
        tr::action(model.lang, action),
        kind,
        (!model.busy).then_some(Message::Act(action)),
    )
}

pub(crate) fn input<'a>(
    model: &Model,
    placeholder: &str,
    value: &str,
    on_input: impl Fn(String) -> Message + 'a,
) -> iced::widget::TextInput<'a, Message> {
    let tokens = model.tokens;
    iced::widget::text_input(placeholder, value)
        .on_input(on_input)
        .size(theme::TEXT_BODY)
        .padding([9.0, theme::SPACE_3])
        .style(move |_, status| theme::input(tokens, status))
}

/// A choice among a few, as a row of buttons of which one is marked.
#[cfg_attr(feature = "tasket", tasket_probe_macros::locate)]
pub(crate) fn choice<'a, T: Copy + PartialEq + 'a>(
    model: &Model,
    options: &[(T, &'static str)],
    selected: T,
    on_pick: impl Fn(T) -> Message,
) -> El<'a> {
    let tokens = model.tokens;
    let mut entries = row![].spacing(theme::SPACE_2);
    for &(value, name) in options {
        let chosen = value == selected;
        let mark: El<'a> = if chosen {
            icon(Icon::Check, 16.0, tokens.accent)
        } else {
            Space::new().width(16).height(16).into()
        };
        entries = entries.push(pressable(
            tokens,
            button(
                row![
                    mark,
                    label(name, theme::TEXT_BODY, tokens.text).font(weight(chosen))
                ]
                .spacing(theme::SPACE_2)
                .align_y(Alignment::Center),
            )
            .padding([8.0, theme::SPACE_3])
            .style(move |_, status| theme::quiet(tokens, chosen, status)),
            Some(on_pick(value)),
        ));
    }
    entries.wrap().into()
}
