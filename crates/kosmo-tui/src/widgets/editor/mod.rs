mod document;
mod editing;

use crate::input::Event;
use crate::text::{Line, Span, TextStyle, grapheme_width, width};
use crate::widget::{EventCx, RenderCx, Widget};
use crate::widgets::Bindings;

use document::{Document, Row};
use unicode_segmentation::UnicodeSegmentation;

pub use document::Position;
pub use editing::EditAction;
pub(crate) use editing::{Editing, Outcome};

const MIN_ROWS: usize = 5;

/// Earlier texts, gone through with the up and down keys.
#[derive(Default)]
struct History {
    entries: Vec<String>,
    /// The entry being shown, and what was there before.
    shown: Option<(usize, String)>,
}

/// A text of several lines that can be edited.
pub struct Editor<M> {
    editing: Editing,
    history: History,
    placeholder: String,
    min_rows: usize,
    max_rows: Option<usize>,
    fill: bool,
    frame: bool,
    /// The first row in view.
    scroll: usize,
    page: usize,
    on_submit: Option<Box<dyn Fn(String) -> M>>,
    on_change: Option<Box<dyn Fn() -> M>>,
}

impl<M> Default for Editor<M> {
    fn default() -> Self {
        Self {
            editing: Editing::default(),
            history: History::default(),
            placeholder: String::new(),
            min_rows: 1,
            max_rows: None,
            fill: false,
            frame: true,
            scroll: 0,
            page: MIN_ROWS,
            on_submit: None,
            on_change: None,
        }
    }
}

impl<M> Editor<M> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shown while there is no text.
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    pub fn min_rows(mut self, rows: usize) -> Self {
        self.min_rows = rows.max(1);
        self
    }

    /// Without this, the text takes up to 30% of the screen before it scrolls.
    pub fn max_rows(mut self, rows: usize) -> Self {
        self.max_rows = Some(rows.max(1));
        self
    }

    /// Takes all the rows it can get. The node has to fill its container as well.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// Leaves out the lines above and below the text.
    pub fn frameless(mut self) -> Self {
        self.frame = false;
        self
    }

    /// The message for when the text is to be used.
    pub fn on_submit(mut self, message: impl Fn(String) -> M + 'static) -> Self {
        self.on_submit = Some(Box::new(message));
        self
    }

    /// The message for when the text changed or the cursor moved.
    pub fn on_change(mut self, message: impl Fn() -> M + 'static) -> Self {
        self.on_change = Some(Box::new(message));
        self
    }

    pub fn keys(&mut self) -> &mut Bindings<EditAction> {
        &mut self.editing.keys
    }

    pub fn text(&self) -> String {
        self.editing.document.text()
    }

    pub fn is_empty(&self) -> bool {
        self.editing.document.is_empty()
    }

    /// Replaces the text and puts the cursor at its end. This cannot be undone.
    pub fn set_text(&mut self, text: &str) {
        self.history.shown = None;
        self.show_text(text);
    }

    fn show_text(&mut self, text: &str) {
        self.editing.document.set_text(text);
        self.editing.document.move_to_end();
        self.scroll = 0;
    }

    pub fn insert(&mut self, text: &str) {
        self.editing.document.insert(text);
    }

    pub fn cursor(&self) -> Position {
        self.editing.document.cursor()
    }

    pub fn move_to(&mut self, position: Position) {
        self.editing.document.move_to(position);
    }

    /// The cursor's line up to the cursor, to find completions for.
    pub fn before_cursor(&self) -> &str {
        self.editing.document.before_cursor()
    }

    /// Replaces the last `bytes` before the cursor, as when a completion is chosen.
    pub fn complete(&mut self, bytes: usize, text: &str) {
        self.editing.document.replace_left(bytes, text);
    }

    /// The texts the up key brings back, oldest first.
    pub fn set_history(&mut self, entries: Vec<String>) {
        self.history = History { entries, shown: None };
    }

    pub fn add_to_history(&mut self, text: &str) {
        if !text.trim().is_empty() && self.history.entries.last().is_none_or(|last| last != text) {
            self.history.entries.push(text.to_owned());
        }
        self.history.shown = None;
    }

    fn browse(&mut self, back: bool) -> bool {
        let entries = &self.history.entries;
        let next = match &self.history.shown {
            None if back => entries.len().checked_sub(1),
            Some((index, _)) if back => index.checked_sub(1),
            Some((index, _)) => Some(index + 1),
            None => None,
        };
        let Some(next) = next else { return false };
        let draft = self.history.shown.take().map(|(_, draft)| draft).unwrap_or_else(|| self.editing.document.text());
        match self.history.entries.get(next).cloned() {
            Some(entry) => {
                self.show_text(&entry);
                self.history.shown = Some((next, draft));
            }
            None => self.show_text(&draft),
        }
        true
    }

    fn draw(&mut self, columns: usize, max: usize, parts: &Parts) -> (Vec<Line>, usize, usize) {
        let document = &self.editing.document;
        let rows = document.rows(columns);
        let cursor = document.cursor();
        let offset = document.shown(cursor.line).from_column(cursor.column);
        let cursor_row = rows
            .iter()
            .position(|row| row.line == cursor.line && (row.last || offset < row.range.end))
            .unwrap_or_default();

        self.scroll = self.scroll.clamp((cursor_row + 1).saturating_sub(max), cursor_row);
        self.scroll = self.scroll.min(rows.len().saturating_sub(max));
        let end = rows.len().min(self.scroll + max);
        let mut lines: Vec<Line> = rows[self.scroll..end].iter().map(|row| draw_row(document, row, parts)).collect();
        if document.is_empty() {
            lines = vec![Line::styled(&self.placeholder, parts.placeholder.clone()).truncate(columns, "…")];
        }
        let below = rows.len() - end;

        let row = &rows[cursor_row];
        let text = document.shown(cursor.line).text;
        let before = &text[row.range.start..offset];
        let mut column = width(before);
        if column >= columns {
            // There is no room after the last character, so the cursor stands on it.
            column -= before.graphemes(true).next_back().map_or(0, grapheme_width).min(column);
        }
        let fewest = if self.fill { max } else { self.min_rows.min(max) };
        lines.resize_with(lines.len().max(fewest), Line::new);
        if self.frame {
            lines.insert(0, frame_row('↑', self.scroll, columns, &parts.frame));
            lines.push(frame_row('↓', below, columns, &parts.frame));
        }
        (lines, cursor_row - self.scroll + usize::from(self.frame), column)
    }
}

struct Parts {
    paste: TextStyle,
    placeholder: TextStyle,
    frame: TextStyle,
}

fn draw_row(document: &Document, row: &Row, parts: &Parts) -> Line {
    let shown = document.shown(row.line);
    let mut line = Line::new();
    let mut start = row.range.start;
    for (_, label) in &shown.labels {
        let (from, to) = (label.start.clamp(start, row.range.end), label.end.clamp(start, row.range.end));
        line.push(Span::plain(&shown.text[start..from]));
        line.push(Span::new(&shown.text[from..to], parts.paste.clone()));
        start = to;
    }
    line.push(Span::plain(&shown.text[start..row.range.end]));
    line
}

fn frame_row(arrow: char, hidden: usize, columns: usize, style: &TextStyle) -> Line {
    let text = if hidden > 0 { format!("─── {arrow} {hidden} more ") } else { String::new() };
    let rest = "─".repeat(columns.saturating_sub(width(&text)));
    Line::styled(text + &rest, style.clone()).truncate(columns, "")
}

impl<M: 'static> Widget<M> for Editor<M> {
    fn kind(&self) -> &'static str {
        "editor"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let frame = if self.frame { 2 } else { 0 };
        let mut max = if self.fill {
            cx.rows().saturating_sub(frame).max(1)
        } else {
            (cx.rows() * 3 / 10).max(self.min_rows).max(MIN_ROWS)
        };
        if let Some(limit) = self.max_rows {
            max = max.min(limit);
        }
        self.page = max;
        let parts =
            Parts { paste: cx.part("paste"), placeholder: cx.part("placeholder"), frame: cx.part_style("frame").text };
        let (lines, row, column) = self.draw(cx.columns(), max, &parts);
        if cx.focused() {
            let shape = cx.part_style("cursor").cursor.unwrap_or_default();
            cx.set_cursor(row, column, shape);
        }
        lines
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<M>) -> bool {
        let outcome = self.editing.handle(event, cx.columns().max(1), self.page);
        match outcome {
            Outcome::Ignored => return false,
            Outcome::Nothing => return true,
            Outcome::Submit => {
                let Some(message) = &self.on_submit else { return false };
                cx.emit(message(self.editing.document.text()));
                return true;
            }
            Outcome::AtTop if !self.browse(true) => {
                self.editing.document.move_line_start();
            }
            Outcome::AtBottom if !self.browse(false) => {
                self.editing.document.move_line_end();
            }
            _ => {}
        }
        if let Some(message) = &self.on_change {
            cx.emit(message());
        }
        true
    }

    fn focusable(&self) -> bool {
        true
    }
}
