use std::any::Any;
use std::time::{Duration, Instant};

use crate::input::Event;
use crate::sheet::{StyleSheet, Subject};
use crate::style::{CursorShape, Style};
use crate::text::{Line, TextStyle};

/// Something on the screen that draws itself. `M` is the type of the messages the application gets from its widgets.
pub trait Widget<M: 'static>: Any {
    /// The name stylesheets know the widget by.
    fn kind(&self) -> &'static str;

    /// Draws the content, in lines of at most `cx.columns()`. Border, padding and base style are added around it.
    ///
    /// The result is kept until the widget changes, its place gets another size, or the time given to
    /// [`RenderCx::wake_in`] has passed.
    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line>;

    /// Reacts to an event; true when it was meant for this widget, false to offer it to the surrounding ones.
    fn handle(&mut self, _event: &Event, _cx: &mut EventCx<M>) -> bool {
        false
    }

    /// Whether the widget can have the keyboard.
    fn focusable(&self) -> bool {
        false
    }
}

/// A place for the terminal's cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub column: usize,
    pub shape: CursorShape,
}

/// What a widget knows while it draws.
pub struct RenderCx<'a> {
    pub(crate) columns: usize,
    pub(crate) rows: usize,
    pub(crate) now: Instant,
    pub(crate) motion: bool,
    pub(crate) style: &'a Style,
    pub(crate) sheet: &'a StyleSheet,
    pub(crate) subject: Subject<'a>,
    pub(crate) rows_read: bool,
    pub(crate) wake: Option<Instant>,
    pub(crate) cursor: Option<Cursor>,
}

impl RenderCx<'_> {
    pub fn columns(&self) -> usize {
        self.columns
    }

    /// Rows the widget may use: a guide for widgets that scroll their content.
    pub fn rows(&mut self) -> usize {
        self.rows_read = true;
        self.rows
    }

    pub fn now(&self) -> Instant {
        self.now
    }

    pub fn focused(&self) -> bool {
        self.subject.states.iter().any(|state| state == "focus")
    }

    /// The widget's own style, already applied to whatever it draws.
    pub fn style(&self) -> &Style {
        self.style
    }

    /// The style of one of the widget's parts, `kind::part` in the stylesheet.
    pub fn part(&self, part: &str) -> TextStyle {
        self.part_style(part).text
    }

    pub fn part_style(&self, part: &str) -> Style {
        self.sheet.part(&self.subject, part)
    }

    /// Shows the terminal's cursor here.
    pub fn set_cursor(&mut self, row: usize, column: usize, shape: CursorShape) {
        self.cursor = Some(Cursor { row, column, shape });
    }

    /// Moves the cursor that a widget drawn as part of this one has set.
    pub fn shift_cursor(&mut self, rows: usize, columns: usize) {
        if let Some(cursor) = &mut self.cursor {
            cursor.row += rows;
            cursor.column += columns;
        }
    }

    /// Whether things may move. Off when the user asked for less motion.
    pub fn motion(&self) -> bool {
        self.motion
    }

    /// Asks to be drawn again after `delay`.
    pub fn wake_in(&mut self, delay: Duration) {
        let at = self.now + delay;
        self.wake = Some(self.wake.map_or(at, |wake| wake.min(at)));
    }

    /// The step an animation that began at `start` is at, or 0 without motion. Arranges the next step.
    pub fn frame(&mut self, start: Instant, step: Duration) -> usize {
        if !self.motion || step.is_zero() {
            return 0;
        }
        let elapsed = self.now.saturating_duration_since(start);
        let index = elapsed.as_nanos() / step.as_nanos();
        let next = step.as_nanos() - elapsed.as_nanos() % step.as_nanos();
        self.wake_in(Duration::from_nanos(next as u64));
        index as usize
    }
}

/// What a widget can do while it handles an event.
pub struct EventCx<'a, M> {
    pub(crate) now: Instant,
    pub(crate) columns: usize,
    pub(crate) messages: &'a mut Vec<M>,
    pub(crate) changed: bool,
}

impl<M> EventCx<'_, M> {
    /// Tells the application something.
    pub fn emit(&mut self, message: M) {
        self.messages.push(message);
    }

    /// Has the widget drawn again.
    pub fn redraw(&mut self) {
        self.changed = true;
    }

    pub fn now(&self) -> Instant {
        self.now
    }

    /// The columns the widget's content had when it was last drawn.
    pub fn columns(&self) -> usize {
        self.columns
    }
}
