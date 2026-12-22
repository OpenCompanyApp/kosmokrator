use std::fmt::Write;
use std::io;

use crate::color::ColorDepth;
use crate::lines::Lines;
use crate::style::CursorShape;
use crate::terminal::Terminal;
use crate::ui::{Frame, Size};
use crate::widget::Cursor;

/// How the interface uses the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Below the shell prompt. What scrolls off the top stays in the terminal's scrollback.
    #[default]
    Inline,
    /// The whole window, which looks as before when the program ends.
    Fullscreen,
}

// Terminals that know it show everything between these two at once.
const BEGIN: &str = "\x1b[?2026h\x1b[?25l";
const END: &str = "\x1b[?2026l";

/// Brings frames to a terminal, sending only what changed.
#[derive(Debug, Default)]
pub struct Screen {
    mode: Mode,
    depth: ColorDepth,
    /// The last frame and the size it was drawn for.
    previous: Option<(Lines, Size)>,
    /// Row in the window, column and shape of the cursor.
    cursor: Option<(Option<usize>, usize, CursorShape)>,
    /// The line of the frame the terminal's cursor is on.
    row: usize,
    /// Lines written so far, which tells what is above the window.
    written: usize,
    /// Lines above the window that are still what the frame says.
    settled: usize,
    /// Whether there is something on the screen that has to go first.
    dirty: bool,
    /// Whether everything above the window was written before.
    resumed: bool,
}

impl Screen {
    pub fn new(mode: Mode, depth: ColorDepth) -> Self {
        Self { mode, depth, ..Self::default() }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Has the next frame drawn completely, on an empty screen.
    pub fn redraw(&mut self) {
        self.previous = None;
        self.dirty = true;
    }

    /// Goes on below whatever is on the terminal now, for example after another program used it. Lines that were in
    /// the scrollback before are not written again.
    pub fn restart(&mut self) {
        *self = Self { resumed: self.resumed || self.previous.is_some(), ..Self::new(self.mode, self.depth) };
    }

    pub fn draw(&mut self, frame: &Frame, terminal: &mut dyn Terminal) -> io::Result<()> {
        let size = terminal.size();
        let mut out = String::new();
        match self.mode {
            Mode::Inline => self.draw_inline(&frame.lines, size, &mut out),
            Mode::Fullscreen => self.draw_fullscreen(&frame.lines, size, &mut out),
        }
        let top = frame.lines.len().saturating_sub(size.rows);
        let cursor = frame.cursor.map(|cursor| (cursor.row.checked_sub(top), cursor.column, cursor.shape));
        if !out.is_empty() || cursor != self.cursor {
            if out.is_empty() {
                out.push_str(BEGIN);
            }
            self.place_cursor(frame.cursor, frame.lines.len(), size, &mut out);
            out.push_str(END);
            terminal.write(&out)?;
        }
        self.cursor = cursor;
        self.previous = Some((frame.lines.clone(), size));
        Ok(())
    }

    /// Leaves the cursor below the interface, ready for the shell.
    pub fn finish(&mut self, terminal: &mut dyn Terminal) -> io::Result<()> {
        let mut out = String::new();
        if let (Mode::Inline, Some((lines, _))) = (self.mode, &self.previous)
            && !lines.is_empty()
        {
            move_rows(self.row, lines.len() - 1, &mut out);
            out.push_str("\r\n");
        }
        out.push_str("\x1b[0 q\x1b[?25h");
        terminal.write(&out)?;
        self.restart();
        Ok(())
    }

    fn write_lines(&self, lines: &Lines, from: usize, count: usize, out: &mut String) {
        for (index, line) in lines.from(from).take(count).enumerate() {
            if index > 0 {
                out.push_str("\r\n");
            }
            out.push_str("\x1b[2K");
            line.write_ansi(self.depth, out);
        }
    }

    fn draw_inline(&mut self, lines: &Lines, size: Size, out: &mut String) {
        let Some((previous, known)) = self.previous.take() else {
            return self.write_all(lines, size, self.dirty, out);
        };
        if known != size {
            return self.write_all(lines, size, true, out);
        }
        let Some(first) = lines.first_difference(&previous) else { return };
        let (count, before) = (lines.len(), previous.len());
        self.settled = self.settled.min(first);
        let window = self.written.saturating_sub(size.rows);
        if before > size.rows && count < before {
            return self.write_window(lines, size, out);
        }
        if first < window {
            return self.write_all(lines, size, true, out);
        }
        // After shrinking, the scrollback holds lines that are due again; they must not get there twice.
        if window < self.settled && count > window + size.rows {
            return self.write_window(lines, size, out);
        }

        out.push_str(BEGIN);
        if first >= count {
            // Only lines at the end went away.
            let last = count.saturating_sub(1);
            move_rows(self.row, last, out);
            out.push('\r');
            self.row = last;
            if count > 0 {
                out.push_str("\x1b[1B");
            }
            // Everything below the last line is ours.
            out.push_str("\x1b[J");
            if count > 0 {
                out.push_str("\x1b[1A");
            }
        } else {
            if first > self.row && first >= before {
                // New rows have to be made, not only moved to.
                move_rows(self.row, before.saturating_sub(1), out);
                out.push_str(&"\r\n".repeat(first - before.saturating_sub(1)));
            } else {
                move_rows(self.row, first, out);
            }
            out.push('\r');
            let last = if count == before { last_difference(lines, &previous, first) } else { count - 1 };
            self.write_lines(lines, first, last + 1 - first, out);
            self.row = last;
            if before > count {
                out.push_str("\r\n\x1b[J\x1b[1A");
            }
        }
        self.written = self.written.max(count);
        self.settled = self.settled.max(self.written.saturating_sub(size.rows));
    }

    /// Writes the whole frame, below what is there or on an emptied terminal.
    fn write_all(&mut self, lines: &Lines, size: Size, clear: bool, out: &mut String) {
        out.push_str(BEGIN);
        out.push_str(if clear { "\x1b[2J\x1b[3J\x1b[H" } else { "\r" });
        let from = if self.resumed && !clear { lines.len().saturating_sub(size.rows) } else { 0 };
        self.write_lines(lines, from, lines.len() - from, out);
        self.dirty = false;
        self.resumed = false;
        self.row = lines.len().saturating_sub(1);
        self.written = lines.len();
        self.settled = lines.len().saturating_sub(size.rows);
    }

    /// Writes the window from its top, after lines that never reached the scrollback.
    fn write_window(&mut self, lines: &Lines, size: Size, out: &mut String) {
        let count = lines.len();
        let from = count.saturating_sub(size.rows).min(self.settled);
        out.push_str(BEGIN);
        out.push_str("\x1b[H\x1b[J");
        self.write_lines(lines, from, count - from, out);
        self.row = count.saturating_sub(1);
        self.written = count;
        self.settled = self.settled.max(count.saturating_sub(size.rows));
    }

    fn draw_fullscreen(&mut self, lines: &Lines, size: Size, out: &mut String) {
        let previous = self.previous.take().filter(|(_, known)| *known == size);
        let skip = lines.len().saturating_sub(size.rows);
        if previous.is_none() {
            out.push_str(BEGIN);
            out.push_str("\x1b[2J");
        }
        let old = previous.as_ref().map(|(old, _)| old.from(old.len().saturating_sub(size.rows)));
        let mut old = old.into_iter().flatten();
        let mut new = lines.from(skip);
        for row in 1..=size.rows {
            let (line, before) = (new.next(), old.next());
            if line.is_some_and(|line| before != Some(line)) || (line.is_none() && before.is_some()) {
                if out.is_empty() {
                    out.push_str(BEGIN);
                }
                let _ = write!(out, "\x1b[{row};1H\x1b[2K");
                if let Some(line) = line {
                    line.write_ansi(self.depth, out);
                }
            }
        }
    }

    fn place_cursor(&mut self, cursor: Option<Cursor>, count: usize, size: Size, out: &mut String) {
        let top = count.saturating_sub(size.rows);
        let Some(cursor) = cursor.filter(|cursor| (top..count).contains(&cursor.row)) else {
            out.push_str("\x1b[?25l");
            return;
        };
        let column = cursor.column.min(size.columns.saturating_sub(1)) + 1;
        match self.mode {
            Mode::Inline => {
                move_rows(self.row, cursor.row, out);
                self.row = cursor.row;
                let _ = write!(out, "\x1b[{column}G");
            }
            Mode::Fullscreen => {
                let _ = write!(out, "\x1b[{};{column}H", cursor.row - top + 1);
            }
        }
        let _ = write!(out, "\x1b[{} q\x1b[?25h", cursor.shape.code());
    }
}

fn move_rows(from: usize, to: usize, out: &mut String) {
    let _ = match to.cmp(&from) {
        std::cmp::Ordering::Less => write!(out, "\x1b[{}A", from - to),
        std::cmp::Ordering::Equal => Ok(()),
        std::cmp::Ordering::Greater => write!(out, "\x1b[{}B", to - from),
    };
}

fn last_difference(new: &Lines, old: &Lines, first: usize) -> usize {
    let differs = new.from(first).zip(old.from(first)).enumerate().filter(|(_, (a, b))| a != b);
    first + differs.last().map_or(0, |(offset, _)| offset)
}
