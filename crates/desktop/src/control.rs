// SPDX-License-Identifier: AGPL-3.0-or-later
//! Keyboard use of the window (DESIGN.md, "Accessibility and
//! verification"). Iced 0.14 gives keyboard focus to text fields only, so
//! three small widgets add what is missing:
//!
//! - [`Press`] wraps a button: Tab reaches it, a ring shows it, Enter and
//!   Space press it.
//! - [`FocusRoot`] wraps the whole view: Tab and Shift+Tab move the focus
//!   in the order of the tree, the control that got it is scrolled into
//!   sight, and Escape is passed on.
//! - [`Inert`] wraps what lies under a dialog, so that neither the focus
//!   nor a key reaches it.
//!
//! The ring shows after a key moved the focus and goes with the next
//! click: somebody using the mouse never sees it.

use iced::advanced::widget::operation::focusable::{focus_next, focus_previous};
use iced::advanced::widget::operation::scrollable::AbsoluteOffset;
use iced::advanced::widget::operation::{Focusable, Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::keyboard::{self, Key, key::Named};
use iced::{
    Border, Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, touch,
};

/// How far the ring stands off the control.
const RING_GAP: f32 = 2.0;
const RING_WIDTH: f32 = 2.0;
/// How much of the page stays visible around a control scrolled into
/// sight.
const REVEAL_MARGIN: f32 = 24.0;

#[derive(Default)]
struct Focus {
    focused: bool,
}

impl Focusable for Focus {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
    }

    fn unfocus(&mut self) {
        self.focused = false;
    }
}

pub struct Press<'a, Message> {
    content: Element<'a, Message>,
    on_press: Option<Message>,
    ring: Color,
    radius: f32,
}

/// `content` is the button as the mouse uses it; `on_press` is what Enter
/// and Space publish, and `None` takes the control out of the Tab order.
pub fn press<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    on_press: Option<Message>,
    ring: Color,
    radius: f32,
) -> Press<'a, Message> {
    Press {
        content: content.into(),
        on_press,
        ring,
        radius,
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Press<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Focus>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Focus::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let content = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(content.size(), vec![content])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let focus = tree.state.downcast_mut::<Focus>();
        if self.on_press.is_some() {
            operation.focusable(None, layout.bounds(), focus);
        } else {
            focus.focused = false;
        }
        operation.traverse(&mut |operation| {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout.children().next().expect("the content's layout"),
                renderer,
                operation,
            );
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().expect("the content's layout"),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let focus = tree.state.downcast_mut::<Focus>();
        if !focus.focused {
            return;
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                focus.focused = false;
                shell.request_redraw();
            }
            // Not a key that is held down: one press, one message.
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Enter | Named::Space),
                repeat: false,
                ..
            }) if !shell.is_event_captured() => match &self.on_press {
                Some(message) => {
                    shell.publish(message.clone());
                    shell.capture_event();
                }
                None => focus.focused = false,
            },
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.children().next().expect("the content's layout"),
            cursor,
            viewport,
        );
        if tree.state.downcast_ref::<Focus>().focused && self.on_press.is_some() {
            use iced::advanced::Renderer as _;
            renderer.fill_quad(
                renderer::Quad {
                    bounds: layout.bounds().expand(RING_GAP + RING_WIDTH),
                    border: Border {
                        color: self.ring,
                        width: RING_WIDTH,
                        radius: (self.radius + RING_GAP + RING_WIDTH).into(),
                    },
                    ..renderer::Quad::default()
                },
                Color::TRANSPARENT,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().expect("the content's layout"),
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().expect("the content's layout"),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: Clone + 'a> From<Press<'a, Message>> for Element<'a, Message> {
    fn from(press: Press<'a, Message>) -> Self {
        Self::new(press)
    }
}

/// Passes drawing, layout and the mouse through to `content`, and neither
/// keys nor the focus when `inert` is set.
pub struct Inert<'a, Message> {
    content: Element<'a, Message>,
    inert: bool,
}

pub fn inert<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    inert: bool,
) -> Inert<'a, Message> {
    Inert {
        content: content.into(),
        inert,
    }
}

/// Takes the focus off everything it meets.
struct Unfocus;

impl Operation for Unfocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        state.unfocus();
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Inert<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.inert {
            // What had the focus when the dialog came up gives it up; the
            // operation itself sees nothing in here.
            self.content
                .as_widget_mut()
                .operate(tree, layout, renderer, &mut Unfocus);
        } else {
            self.content
                .as_widget_mut()
                .operate(tree, layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if self.inert && matches!(event, Event::Keyboard(_)) {
            return;
        }
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a> From<Inert<'a, Message>> for Element<'a, Message> {
    fn from(inert: Inert<'a, Message>) -> Self {
        Self::new(inert)
    }
}

pub struct FocusRoot<'a, Message> {
    content: Element<'a, Message>,
    on_escape: Option<Message>,
}

pub fn focus_root<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    on_escape: Option<Message>,
) -> FocusRoot<'a, Message> {
    FocusRoot {
        content: content.into(),
        on_escape,
    }
}

/// Finds the control that has the focus and the scrollable it lies in,
/// and on its second run scrolls that one until the control is in sight.
#[derive(Default)]
struct Reveal {
    /// Counts the scrollables in the order they are met.
    met: usize,
    /// The scrollable that was just met, until its content is entered.
    entering: Option<usize>,
    /// The scrollables the traversal is inside of, outermost first.
    inside: Vec<usize>,
    /// The focused control's bounds and its innermost scrollable.
    found: Option<(Rectangle, Option<usize>)>,
    scroll: Option<(Rectangle, usize)>,
}

impl Operation for Reveal {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let entered = self.entering.take();
        self.inside.extend(entered);
        operate(self);
        if entered.is_some() {
            self.inside.pop();
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        let index = self.met;
        self.met += 1;
        self.entering = Some(index);
        let Some((control, target)) = self.scroll else {
            return;
        };
        if target != index {
            return;
        }
        let top = control.y - translation.y;
        let bottom = top + control.height;
        let by = if top < bounds.y + REVEAL_MARGIN {
            top - bounds.y - REVEAL_MARGIN
        } else if bottom > bounds.y + bounds.height - REVEAL_MARGIN {
            // Never so far that the control's top leaves the view.
            (bottom - bounds.y - bounds.height + REVEAL_MARGIN).min(top - bounds.y - REVEAL_MARGIN)
        } else {
            0.0
        };
        if by != 0.0 {
            state.scroll_by(AbsoluteOffset { x: 0.0, y: by }, bounds, content_bounds);
        }
    }

    fn focusable(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        // Not the content of a scrollable: a focusable enters nothing.
        self.entering = None;
        if state.is_focused() {
            self.found = Some((bounds, self.inside.last().copied()));
        }
    }

    fn finish(&self) -> Outcome<()> {
        match (self.scroll, self.found) {
            (None, Some((control, Some(target)))) => Outcome::Chain(Box::new(Self {
                scroll: Some((control, target)),
                ..Self::default()
            })),
            _ => Outcome::None,
        }
    }
}

/// Whether anything has the focus.
#[derive(Default)]
struct AnyFocused(bool);

impl Operation for AnyFocused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        self.0 |= state.is_focused();
    }
}

impl<Message: Clone> FocusRoot<'_, Message> {
    fn any_focused(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer) -> bool {
        let mut found = AnyFocused::default();
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, &mut found);
        found.0
    }

    fn run(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: impl Operation + 'static,
    ) {
        let mut operation: Box<dyn Operation> = Box::new(operation);
        loop {
            self.content
                .as_widget_mut()
                .operate(tree, layout, renderer, operation.as_mut());
            match operation.finish() {
                Outcome::Chain(next) => operation = next,
                _ => break,
            }
        }
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for FocusRoot<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        if shell.is_event_captured() {
            return;
        }
        let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
            return;
        };
        match key {
            Key::Named(Named::Tab) => {
                // Iced's own step off either end leaves nothing focused;
                // a second one arrives at the other end.
                for _ in 0..2 {
                    if modifiers.shift() {
                        self.run(tree, layout, renderer, focus_previous());
                    } else {
                        self.run(tree, layout, renderer, focus_next());
                    }
                    if self.any_focused(tree, layout, renderer) {
                        break;
                    }
                }
                self.run(tree, layout, renderer, Reveal::default());
                shell.capture_event();
                shell.request_redraw();
            }
            Key::Named(Named::Escape) => {
                if let Some(message) = &self.on_escape {
                    shell.publish(message.clone());
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a, Message: Clone + 'a> From<FocusRoot<'a, Message>> for Element<'a, Message> {
    fn from(root: FocusRoot<'a, Message>) -> Self {
        Self::new(root)
    }
}
