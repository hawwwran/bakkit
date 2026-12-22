// SPDX-License-Identifier: AGPL-3.0-or-later
//! The window as a running program (ADR 0012, section 1): Iced's event
//! loop around [`Session`], with every effect carried out on a worker
//! thread and its answer fed back in.
//!
//! The program is a daemon in Iced's sense: it goes on without a window.
//! Closing the window closes the window; the agent, which lives in
//! [`Backend`], backs up until Quit.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use bakkit_agent::agent::{AgentState, Status};
use bakkit_platform_linux::{APP_ID, choose_folder, start_at_login, starts_at_login};
use iced::{Element, Size, Subscription, Task, clipboard, theme, window};

use crate::backend::{Backend, Signal};
use crate::effects;
use crate::facts::Action;
use crate::model::Message;
use crate::text::{self, Clock, Lang};
use crate::update::{Effect, Input, Session};
use crate::view;

/// DESIGN.md: the default window is 1100x740 and works down to 820x600;
/// the smallest it gets is what a 200 percent scale leaves of the latter.
const DEFAULT_SIZE: Size = Size::new(1100.0, 740.0);
const SMALLEST_SIZE: Size = Size::new(410.0, 300.0);
/// How often the agent's state is read. Reading it never waits.
const TICK: Duration = Duration::from_millis(500);
/// How long the recovery words stay on the clipboard.
const COPIED_FOR: Duration = Duration::from_secs(60);
/// How long after an attempt to clear them comes the next.
const CLEAR_RETRY: Duration = Duration::from_secs(10);

/// What the socket's thread tells the thread that owns the window.
#[derive(Default)]
pub struct Signals {
    pending: Mutex<Pending>,
    changed: Condvar,
}

#[derive(Default)]
struct Pending {
    activate: bool,
    ended: bool,
    /// What the window is to do once it is there.
    action: Option<Action>,
}

impl Signals {
    pub fn notify(&self, signal: Signal) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        match signal {
            Signal::Activate => pending.activate = true,
            Signal::Ended => pending.ended = true,
        }
        self.changed.notify_all();
    }

    /// Asks for the window, and for `action` in it: the tray's entries
    /// that lead somewhere.
    pub fn ask(&self, action: Option<Action>) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.activate = true;
        if action.is_some() {
            pending.action = action;
        }
        self.changed.notify_all();
    }

    fn take_action(&self) -> Option<Action> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.action.take()
    }

    /// Whether the window was asked for since this was last called.
    pub fn take_activate(&self) -> bool {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut pending.activate)
    }

    /// Waits until the window is asked for or an agent ended.
    pub fn wait(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        while !pending.activate && !pending.ended {
            pending = self
                .changed
                .wait(pending)
                .unwrap_or_else(PoisonError::into_inner);
        }
        pending.ended = false;
    }
}

fn fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// The recovery words on the clipboard, until they are cleared from it.
struct Copied {
    /// Not the words: this outlives the window they were shown in.
    fingerprint: u64,
    /// Wall-clock time: a monotonic clock stands still while the computer
    /// sleeps.
    due: SystemTime,
}

struct App {
    session: Session,
    backend: Arc<Backend>,
    signals: Arc<Signals>,
    window: Option<window::Id>,
    focused: bool,
    copied: Option<Copied>,
    /// Tasket's widget picker, in a dev build with the feature `tasket`.
    #[cfg(feature = "tasket")]
    probe: tasket_probe::Probe,
}

#[derive(Debug, Clone)]
enum Event {
    View(Message),
    Input(Box<Input>),
    Tick,
    CloseRequested,
    Closed(window::Id),
    Resized(Size),
    Focused(bool),
    /// The recovery words are no longer on the clipboard.
    CopiedGone,
    SystemTheme(theme::Mode),
    /// The agent was stopped for Quit.
    Stopped,
    Nothing,
    #[cfg(feature = "tasket")]
    Probe(tasket_probe::Message),
}

/// What is shown until the agent's first answer, and when there is none.
fn no_status() -> Status {
    Status {
        state: AgentState::InitialSetup,
        detail: None,
        server_url: None,
        alias: None,
        roots: Vec::new(),
        queued_paths: 0,
        spooled_versions: 0,
        spool_bytes: 0,
        spool_budget: 0,
        last_commit_seq: None,
        last_commit_at: None,
        pending_versions: 0,
        next_removal_at: None,
        issues: Vec::new(),
        keys_open: false,
        working_on: None,
    }
}

/// The approved icon for desktops that take a window's icon from the
/// window (X11). Wayland takes it from the desktop entry of the
/// application ID.
fn window_icon() -> Option<window::Icon> {
    let png = include_bytes!("../../../assets/icons/bakkit-64.png");
    let pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    let (width, height) = pixels.dimensions();
    window::icon::from_rgba(pixels.into_raw(), width, height).ok()
}

async fn off_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

/// The destination is a text field too: what cannot be shown there
/// cannot be chosen for it.
async fn chosen_text(title: &'static str) -> Result<Option<String>, String> {
    Ok(choose_folder(title)
        .await?
        .map(|path| path.to_string_lossy().into_owned()))
}

impl App {
    fn boot(backend: Arc<Backend>, signals: Arc<Signals>, show: bool) -> (Self, Task<Event>) {
        let mut settings = effects::load_settings(backend.directory());
        // Outside the sandbox the autostart entry is what counts: another
        // tool may have removed it.
        if let Some(present) = starts_at_login()
            && (present || settings.start_at_login.is_some())
        {
            settings.start_at_login = Some(present);
        }
        let session = Session::new(
            settings,
            backend.status().unwrap_or_else(no_status),
            Clock::system(),
            Lang::of_session(),
        );
        let mut app = Self {
            session,
            backend,
            signals,
            window: None,
            focused: false,
            copied: None,
            #[cfg(feature = "tasket")]
            probe: tasket_probe::Probe::new(),
        };
        let mut tasks = vec![iced::system::theme().map(Event::SystemTheme)];
        if show {
            tasks.push(app.show());
        }
        (app, Task::batch(tasks))
    }

    /// Opens the window, or brings the open one to the front.
    fn show(&mut self) -> Task<Event> {
        if let Some(id) = self.window {
            return window::gain_focus(id);
        }
        let (id, open) = window::open(window::Settings {
            size: DEFAULT_SIZE,
            min_size: Some(SMALLEST_SIZE),
            // Closing is the session's decision: the first time it says
            // that Bakkit goes on in the background.
            exit_on_close_request: false,
            icon: window_icon(),
            platform_specific: window::settings::PlatformSpecific {
                application_id: APP_ID.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        self.window = Some(id);
        self.session.update(Input::Resized(DEFAULT_SIZE.width));
        open.map(|_| Event::Nothing)
    }

    fn carry_out(&mut self, effects: Vec<Effect>) -> Task<Event> {
        Task::batch(effects.into_iter().map(|effect| self.one(effect)))
    }

    fn one(&mut self, effect: Effect) -> Task<Event> {
        let lang = self.session.model.lang;
        match effect {
            Effect::CloseWindow => {
                // The desktop keeps what a closed window had copied.
                let clear = self.clear_copied();
                clear.chain(self.window.take().map_or_else(Task::none, window::close))
            }
            Effect::CopyWords(words) => {
                self.copied = Some(Copied {
                    fingerprint: fingerprint(&words),
                    due: SystemTime::now() + COPIED_FOR,
                });
                clipboard::write(words)
            }
            Effect::Quit => {
                let backend = Arc::clone(&self.backend);
                self.clear_copied()
                    .chain(Task::perform(off_thread(move || backend.stop()), |_| {
                        Event::Stopped
                    }))
            }
            Effect::ChooseFolder => {
                Task::perform(choose_folder(text::add_folder(lang)), |outcome| {
                    Event::Input(Box::new(Input::FolderChosen(outcome)))
                })
            }
            Effect::ChooseDestination => {
                Task::perform(chosen_text(text::restore_to(lang)), |outcome| {
                    Event::Input(Box::new(Input::DestinationChosen(outcome)))
                })
            }
            Effect::StartAtLogin(on) => {
                let mut arguments = vec!["--background".to_owned()];
                if self.backend.allows_loopback_http() {
                    arguments.push("--allow-loopback-http".to_owned());
                }
                let reason = text::start_at_login_reason(lang).to_owned();
                Task::perform(start_at_login(on, arguments, reason), |outcome| {
                    Event::Input(Box::new(Input::StartedAtLogin(outcome)))
                })
            }
            effect => {
                let backend = Arc::clone(&self.backend);
                let now = self.session.model.clock.now;
                Task::perform(
                    off_thread(move || effects::perform(&backend, effect, now)),
                    |answer| {
                        answer
                            .flatten()
                            .map_or(Event::Nothing, |input| Event::Input(Box::new(input)))
                    },
                )
            }
        }
    }

    /// Takes the recovery words off the clipboard, unless something else
    /// was copied since. They stay noted for another attempt until the
    /// clipboard is seen without them.
    fn clear_copied(&self) -> Task<Event> {
        let Some(copied) = &self.copied else {
            return Task::none();
        };
        let words = copied.fingerprint;
        clipboard::read().then(move |held| match held {
            // The desktop may refuse the write without a word: the next
            // attempt sees whether they are gone.
            Some(held) if fingerprint(&held) == words => clipboard::write(String::new()),
            Some(_) => Task::done(Event::CopiedGone),
            None => Task::none(),
        })
    }

    /// Wayland shows the clipboard only to the window that has the focus,
    /// so a minute that ends without it is made up for when it is back.
    fn clear_copied_when_due(&mut self) -> Task<Event> {
        let now = SystemTime::now();
        match &mut self.copied {
            Some(copied) if self.focused && now >= copied.due => {
                copied.due = now + CLEAR_RETRY;
                self.clear_copied()
            }
            _ => Task::none(),
        }
    }

    fn update(&mut self, event: Event) -> Task<Event> {
        match event {
            Event::View(message) => {
                let effects = self.session.update(Input::View(message));
                self.carry_out(effects)
            }
            Event::Input(input) => {
                let effects = self.session.update(*input);
                self.carry_out(effects)
            }
            Event::Tick => {
                // `bakkit agent quit`, or an agent that gave up.
                if self.backend.ended() {
                    return self.clear_copied().chain(iced::exit());
                }
                let shown = if self.signals.take_activate() {
                    self.show()
                } else {
                    Task::none()
                };
                let mut effects = self.session.update(Input::Tick {
                    now: Clock::system().now,
                    status: self.backend.status(),
                });
                // After the tick: the action meets the state it was
                // offered for.
                if let Some(action) = self.signals.take_action() {
                    effects.extend(self.session.update(Input::View(Message::Act(action))));
                }
                let clear = self.clear_copied_when_due();
                Task::batch([shown, clear, self.carry_out(effects)])
            }
            Event::CloseRequested => {
                let effects = self.session.update(Input::CloseRequested);
                self.carry_out(effects)
            }
            Event::Closed(id) => {
                if self.window == Some(id) {
                    self.window = None;
                    self.focused = false;
                }
                Task::none()
            }
            Event::Resized(size) => {
                self.session.update(Input::Resized(size.width));
                Task::none()
            }
            Event::Focused(focused) => {
                self.focused = focused;
                Task::none()
            }
            Event::CopiedGone => {
                self.copied = None;
                Task::none()
            }
            Event::SystemTheme(mode) => {
                self.session
                    .update(Input::SystemDark(mode == theme::Mode::Dark));
                Task::none()
            }
            Event::Stopped => iced::exit(),
            Event::Nothing => Task::none(),
            #[cfg(feature = "tasket")]
            Event::Probe(message) => self.probe.update(message).map(Event::Probe),
        }
    }

    fn view(&self, _window: window::Id) -> Element<'_, Event> {
        let content = view::view(&self.session.model).map(Event::View);
        #[cfg(feature = "tasket")]
        let content = self.probe.wrap(content, Event::Probe);
        content
    }

    fn subscription(&self) -> Subscription<Event> {
        let subscriptions = [
            iced::time::every(TICK).map(|_| Event::Tick),
            window::close_requests().map(|_| Event::CloseRequested),
            window::close_events().map(Event::Closed),
            window::resize_events().map(|(_, size)| Event::Resized(size)),
            window::events().map(|(_, event)| match event {
                window::Event::Focused => Event::Focused(true),
                window::Event::Unfocused => Event::Focused(false),
                _ => Event::Nothing,
            }),
            iced::system::theme_changes().map(Event::SystemTheme),
        ];
        #[cfg(feature = "tasket")]
        let subscriptions = subscriptions
            .into_iter()
            .chain([self.probe.subscription().map(Event::Probe)]);
        Subscription::batch(subscriptions)
    }
}

/// Runs the event loop until Quit, with the window open from the start
/// when `show` is set. Fails when the desktop gives no window at all.
pub fn run(backend: Arc<Backend>, signals: Arc<Signals>, show: bool) -> iced::Result {
    iced::daemon(
        move || App::boot(Arc::clone(&backend), Arc::clone(&signals), show),
        App::update,
        App::view,
    )
    .title("Bakkit")
    .subscription(App::subscription)
    .theme(|app: &App, _| Some(app.session.model.tokens.theme()))
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_icon_is_the_approved_icon_s_export() {
        assert!(window_icon().is_some());
    }

    #[test]
    fn a_tray_entry_that_leads_somewhere_asks_for_the_window_and_the_place() {
        let signals = Signals::default();
        signals.ask(Some(Action::ReviewPending));
        // A plain "Open" after it does not take the place away.
        signals.ask(None);
        assert!(signals.take_activate());
        assert!(!signals.take_activate());
        assert_eq!(signals.take_action(), Some(Action::ReviewPending));
        assert_eq!(signals.take_action(), None);
    }
}
