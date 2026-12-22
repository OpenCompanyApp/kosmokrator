use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use crate::text::{grapheme_width, width, wrap_chunks};
use crate::widgets::words::{word_left, word_right};

const UNDO_STEPS: usize = 100;
const UNDO_BYTES: usize = 32 * 1024 * 1024;
const KILLS: usize = 50;

/// Pastes of more than this take one character in the text, shown as a label, and are put back when it is read.
const PASTE_LINES: usize = 10;
const PASTE_BYTES: usize = 4000;

/// Pastes are characters from the end of the last private plane, which nothing else is known to use.
const PASTES: Range<u32> = 0x10_f000..0x10_fffe;
const PASTE_LEN: usize = 4;

fn paste_index(char: char) -> Option<usize> {
    PASTES.contains(&u32::from(char)).then(|| (u32::from(char) - PASTES.start) as usize)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: usize,
    /// In bytes, between two characters.
    pub column: usize,
}

struct Snapshot {
    lines: Vec<String>,
    cursor: Position,
}

impl Snapshot {
    fn bytes(&self) -> usize {
        self.lines.iter().map(String::len).sum()
    }
}

/// What the last command was, for commands that go on where it left off.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    Other,
    Typing,
    Kill,
    Yank { from: Position, to: Position },
}

/// Part of a line as it is on the screen.
#[derive(Debug, PartialEq)]
pub struct Row {
    pub line: usize,
    /// Of the shown line.
    pub range: Range<usize>,
    /// Whether the line ends here.
    pub last: bool,
}

/// A line as people see it, with labels for its pastes.
pub struct Shown<'a> {
    pub text: Cow<'a, str>,
    /// Where labels are: the place in the line, and the range in the text.
    pub labels: Vec<(usize, Range<usize>)>,
}

impl Shown<'_> {
    pub fn offset_of(&self, column: usize) -> usize {
        let before = self.labels.iter().take_while(|(place, _)| *place < column);
        before.fold(column, |column, (_, label)| column + label.len() - PASTE_LEN)
    }

    /// The column for a place in the text; within a label, before it or `after` it.
    fn to_column(&self, offset: usize, after: impl Fn(&Range<usize>) -> bool) -> usize {
        let mut column = offset;
        for (place, label) in &self.labels {
            if offset >= label.end {
                column = column + PASTE_LEN - label.len();
            } else if offset > label.start {
                return if after(label) { place + PASTE_LEN } else { *place };
            }
        }
        column
    }
}

/// Text being edited, with a cursor, undo, and what was cut.
pub struct Document {
    lines: Vec<String>,
    cursor: Position,
    undo: VecDeque<Snapshot>,
    undo_bytes: usize,
    redo: Vec<Snapshot>,
    kills: VecDeque<String>,
    last: Last,
    pastes: Vec<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            lines: vec![String::new()],
            cursor: Position::default(),
            undo: VecDeque::new(),
            undo_bytes: 0,
            redo: Vec::new(),
            kills: VecDeque::new(),
            last: Last::Other,
            pastes: Vec::new(),
        }
    }
}

/// Text with `\n` line ends and without other control characters.
fn normalize(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.chars()
        .filter(|char| matches!(char, '\n' | '\t') || !(char.is_control() || paste_index(*char).is_some()))
        .collect()
}

impl Document {
    pub fn cursor(&self) -> Position {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        matches!(&self.lines[..], [line] if line.is_empty())
    }

    /// The whole text, with pastes in full.
    pub fn text(&self) -> String {
        self.expand(&self.lines.join("\n"))
    }

    /// The text of the cursor's line up to the cursor.
    pub fn before_cursor(&self) -> &str {
        &self.lines[self.cursor.line][..self.cursor.column]
    }

    /// Starts over with other text and the cursor at its start. What was cut stays available.
    pub fn set_text(&mut self, text: &str) {
        let kills = std::mem::take(&mut self.kills);
        *self = Self { lines: normalize(text).split('\n').map(str::to_owned).collect(), kills, ..Self::default() };
    }

    pub fn move_to(&mut self, position: Position) {
        self.last = Last::Other;
        self.cursor.line = position.line.min(self.lines.len() - 1);
        self.cursor.column = self.boundary(position.column);
    }

    pub fn move_to_end(&mut self) {
        self.move_to(Position { line: usize::MAX, column: usize::MAX });
    }

    /// The last place between two characters of the cursor's line that is not past `column`.
    fn boundary(&self, column: usize) -> usize {
        let line = &self.lines[self.cursor.line];
        if column >= line.len() {
            return line.len();
        }
        line.grapheme_indices(true).map(|(start, _)| start).take_while(|start| *start <= column).last().unwrap_or(0)
    }

    // Text

    pub fn insert(&mut self, text: &str) {
        let text = normalize(text);
        if !text.is_empty() {
            self.save();
            self.put(&text);
        }
    }

    /// Inserts typed text. Typing a word is one step to undo.
    pub fn type_text(&mut self, text: &str) {
        let text = normalize(text);
        if text.is_empty() {
            return;
        }
        if self.last != Last::Typing || text.starts_with(char::is_whitespace) {
            self.save();
        }
        self.put(&text);
        self.last = Last::Typing;
    }

    pub fn paste(&mut self, text: &str) {
        let text = normalize(text);
        let long = text.split('\n').count() > PASTE_LINES || text.len() > PASTE_BYTES;
        let char = char::from_u32(PASTES.start + self.pastes.len() as u32).filter(|char| paste_index(*char).is_some());
        match char {
            Some(char) if long => {
                self.pastes.push(text);
                self.save();
                self.put(char.encode_utf8(&mut [0; 4]));
            }
            _ => self.insert(&text),
        }
    }

    pub fn new_line(&mut self) {
        self.insert("\n");
    }

    fn put(&mut self, text: &str) {
        let Position { line, column } = self.cursor;
        let after = self.lines[line].split_off(column);
        let mut parts = text.split('\n');
        self.lines[line].push_str(parts.next().unwrap_or_default());
        let more: Vec<String> = parts.map(str::to_owned).collect();
        self.cursor.line += more.len();
        self.lines.splice(line + 1..line + 1, more);
        let last = &mut self.lines[self.cursor.line];
        self.cursor.column = last.len();
        last.push_str(&after);
    }

    /// Takes out everything between two places and leaves the cursor there.
    fn cut(&mut self, from: Position, to: Position) -> String {
        let after = self.lines[to.line].split_off(to.column);
        let mut cut = self.lines[from.line].split_off(from.column);
        for line in self.lines.drain(from.line + 1..=to.line) {
            cut.push('\n');
            cut.push_str(&line);
        }
        self.lines[from.line].push_str(&after);
        self.cursor = from;
        cut
    }

    fn expand(&self, text: &str) -> String {
        if self.pastes.is_empty() {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        for char in text.chars() {
            match paste_index(char).and_then(|index| self.pastes.get(index)) {
                Some(paste) => out.push_str(paste),
                None => out.push(char),
            }
        }
        out
    }

    /// Replaces the last `bytes` before the cursor.
    pub fn replace_left(&mut self, bytes: usize, text: &str) {
        let column = self.boundary(self.cursor.column.saturating_sub(bytes));
        self.save();
        self.cut(Position { column, ..self.cursor }, self.cursor);
        self.put(&normalize(text));
    }

    // Deleting. These say whether there was anything to delete.

    fn delete_to(&mut self, to: Position) -> bool {
        if to == self.cursor {
            return false;
        }
        self.save();
        self.cut(self.cursor.min(to), self.cursor.max(to));
        true
    }

    fn kill_to(&mut self, to: Position) -> bool {
        if to == self.cursor {
            return false;
        }
        let going_on = self.last == Last::Kill;
        self.save();
        let backward = to < self.cursor;
        let cut = self.cut(self.cursor.min(to), self.cursor.max(to));
        let cut = self.expand(&cut);
        match self.kills.back_mut() {
            Some(kill) if going_on && backward => kill.insert_str(0, &cut),
            Some(kill) if going_on => kill.push_str(&cut),
            _ => self.kills.push_back(cut),
        }
        if self.kills.len() > KILLS {
            self.kills.pop_front();
        }
        self.last = Last::Kill;
        true
    }

    pub fn delete_left(&mut self) -> bool {
        self.delete_to(self.left())
    }

    pub fn delete_right(&mut self) -> bool {
        self.delete_to(self.right())
    }

    pub fn delete_word_left(&mut self) -> bool {
        if self.cursor.column == 0 { self.delete_left() } else { self.kill_to(self.word_left()) }
    }

    pub fn delete_word_right(&mut self) -> bool {
        if self.cursor == self.line_end() { self.delete_right() } else { self.kill_to(self.word_right()) }
    }

    pub fn delete_to_line_start(&mut self) -> bool {
        self.kill_to(Position { column: 0, ..self.cursor })
    }

    pub fn delete_to_line_end(&mut self) -> bool {
        self.kill_to(self.line_end())
    }

    pub fn delete_line(&mut self) -> bool {
        if self.is_empty() {
            return false;
        }
        self.save();
        self.lines.remove(self.cursor.line);
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor.line = self.cursor.line.min(self.lines.len() - 1);
        self.cursor.column = self.boundary(self.cursor.column);
        true
    }

    // Moving. These say whether the cursor moved.

    fn go(&mut self, to: Position) -> bool {
        self.last = Last::Other;
        std::mem::replace(&mut self.cursor, to) != to
    }

    fn line_end(&self) -> Position {
        Position { column: self.lines[self.cursor.line].len(), ..self.cursor }
    }

    fn previous_line_end(&self) -> Position {
        match self.cursor.line.checked_sub(1) {
            Some(line) => Position { line, column: self.lines[line].len() },
            None => self.cursor,
        }
    }

    fn next_line_start(&self) -> Position {
        let line = self.cursor.line + 1;
        if line < self.lines.len() { Position { line, column: 0 } } else { self.cursor }
    }

    fn left(&self) -> Position {
        let line = &self.lines[self.cursor.line];
        match GraphemeCursor::new(self.cursor.column, line.len(), true).prev_boundary(line, 0) {
            Ok(Some(column)) => Position { column, ..self.cursor },
            _ => self.previous_line_end(),
        }
    }

    fn right(&self) -> Position {
        let line = &self.lines[self.cursor.line];
        match GraphemeCursor::new(self.cursor.column, line.len(), true).next_boundary(line, 0) {
            Ok(Some(column)) => Position { column, ..self.cursor },
            _ => self.next_line_start(),
        }
    }

    fn word_left(&self) -> Position {
        if self.cursor.column == 0 {
            return self.previous_line_end();
        }
        let line = &self.lines[self.cursor.line];
        let mut column = word_left(line, self.cursor.column);
        // A paste is a word of its own.
        if let Some(paste) = line[column..self.cursor.column].rfind(|char| paste_index(char).is_some()) {
            let after = column + paste + PASTE_LEN;
            let text_between = !line[after..self.cursor.column].trim().is_empty();
            column = if text_between { after } else { after - PASTE_LEN };
        }
        Position { column, ..self.cursor }
    }

    fn word_right(&self) -> Position {
        if self.cursor == self.line_end() {
            return self.next_line_start();
        }
        let line = &self.lines[self.cursor.line];
        let mut column = word_right(line, self.cursor.column);
        if let Some(paste) = line[self.cursor.column..column].find(|char| paste_index(char).is_some()) {
            let before = self.cursor.column + paste;
            let text_between = !line[self.cursor.column..before].trim().is_empty();
            column = if text_between { before } else { before + PASTE_LEN };
        }
        Position { column, ..self.cursor }
    }

    pub fn move_left(&mut self) -> bool {
        self.go(self.left())
    }

    pub fn move_right(&mut self) -> bool {
        self.go(self.right())
    }

    pub fn move_word_left(&mut self) -> bool {
        self.go(self.word_left())
    }

    pub fn move_word_right(&mut self) -> bool {
        self.go(self.word_right())
    }

    pub fn move_line_start(&mut self) -> bool {
        self.go(Position { column: 0, ..self.cursor })
    }

    pub fn move_line_end(&mut self) -> bool {
        self.go(self.line_end())
    }

    /// Moves up or down by rows on a screen of `columns`, keeping the cursor's column where it can.
    pub fn move_rows(&mut self, rows: isize, columns: usize) -> bool {
        self.last = Last::Other;
        let mut line = self.cursor.line;
        let mut shown = self.shown(line);
        let mut chunks = wrap_chunks(&shown.text, columns);
        let offset = shown.offset_of(self.cursor.column);
        let start_row = chunks.iter().take(chunks.len() - 1).take_while(|chunk| offset >= chunk.end).count();
        let mut left = width(&shown.text[chunks[start_row].start..offset]);

        let mut row = start_row as isize + rows;
        while row < 0 && line > 0 {
            line -= 1;
            shown = self.shown(line);
            chunks = wrap_chunks(&shown.text, columns);
            row += chunks.len() as isize;
        }
        while row >= chunks.len() as isize && line + 1 < self.lines.len() {
            row -= chunks.len() as isize;
            line += 1;
            shown = self.shown(line);
            chunks = wrap_chunks(&shown.text, columns);
        }
        let row = row.clamp(0, chunks.len() as isize - 1) as usize;
        if (line, row) == (self.cursor.line, start_row) {
            return false;
        }

        let chunk = chunks[row].clone();
        let mut offset = chunk.start;
        let mut graphemes: Vec<&str> = shown.text[chunk.clone()].graphemes(true).collect();
        if row + 1 < chunks.len() {
            // The end of this row is where the next one starts.
            graphemes.pop();
        }
        for grapheme in graphemes {
            let wide = grapheme_width(grapheme);
            if wide > left {
                break;
            }
            left -= wide;
            offset += grapheme.len();
        }
        let column = shown.to_column(offset, |label| rows > 0 && label.start < chunk.start);
        self.cursor = Position { line, column };
        true
    }

    /// Moves to the next place `char` is at, or the previous one.
    pub fn jump(&mut self, char: char, forward: bool) -> bool {
        self.last = Last::Other;
        let found = if forward {
            let from = self.right();
            (from.line..self.lines.len()).find_map(|line| {
                let start = if line == from.line { from.column } else { 0 };
                if from == self.cursor {
                    return None;
                }
                self.lines[line][start..].find(char).map(|column| Position { line, column: start + column })
            })
        } else {
            (0..=self.cursor.line).rev().find_map(|line| {
                let end = if line == self.cursor.line { self.cursor.column } else { self.lines[line].len() };
                self.lines[line][..end].rfind(char).map(|column| Position { line, column })
            })
        };
        if let Some(position) = found {
            self.cursor = position;
        }
        found.is_some()
    }

    // Undo and yank

    fn save(&mut self) {
        let snapshot = self.snapshot();
        self.undo_bytes += snapshot.bytes();
        self.undo.push_back(snapshot);
        while self.undo.len() > UNDO_STEPS || (self.undo_bytes > UNDO_BYTES && self.undo.len() > 1) {
            self.undo_bytes -= self.undo.pop_front().map_or(0, |snapshot| snapshot.bytes());
        }
        self.redo.clear();
        self.last = Last::Other;
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { lines: self.lines.clone(), cursor: self.cursor }
    }

    fn restore(&mut self, snapshot: Snapshot) -> Snapshot {
        self.last = Last::Other;
        let lines = std::mem::replace(&mut self.lines, snapshot.lines);
        let cursor = std::mem::replace(&mut self.cursor, snapshot.cursor);
        Snapshot { lines, cursor }
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop_back() else { return false };
        self.undo_bytes -= snapshot.bytes();
        let current = self.restore(snapshot);
        self.redo.push(current);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else { return false };
        let current = self.restore(snapshot);
        self.undo_bytes += current.bytes();
        self.undo.push_back(current);
        true
    }

    /// Puts back what was cut last.
    pub fn yank(&mut self) -> bool {
        let Some(text) = self.kills.back().cloned() else { return false };
        self.save();
        self.put_yanked(&text);
        true
    }

    /// Replaces what was just put back with what was cut before it.
    pub fn yank_pop(&mut self) -> bool {
        let Last::Yank { from, to } = self.last else { return false };
        if self.kills.len() < 2 {
            return false;
        }
        self.save();
        self.cut(from, to);
        self.kills.rotate_right(1);
        let text = self.kills.back().cloned().unwrap_or_default();
        self.put_yanked(&text);
        true
    }

    fn put_yanked(&mut self, text: &str) {
        let from = self.cursor;
        self.put(text);
        self.last = Last::Yank { from, to: self.cursor };
    }

    // The screen

    pub fn shown(&self, line: usize) -> Shown<'_> {
        let line = &self.lines[line];
        if self.pastes.is_empty() {
            return Shown { text: Cow::Borrowed(line), labels: Vec::new() };
        }
        let mut text = String::with_capacity(line.len());
        let mut labels = Vec::new();
        for (place, char) in line.char_indices() {
            match paste_index(char).and_then(|index| Some((index, self.pastes.get(index)?))) {
                Some((index, paste)) => {
                    let start = text.len();
                    let lines = paste.split('\n').count();
                    let size = if lines > PASTE_LINES {
                        format!("+{lines} lines")
                    } else {
                        format!("{} characters", paste.chars().count())
                    };
                    text.push_str(&format!("[paste #{} {size}]", index + 1));
                    labels.push((place, start..text.len()));
                }
                None => text.push(char),
            }
        }
        Shown { text: Cow::Owned(text), labels }
    }

    /// Every row the text takes on a screen of `columns`.
    pub fn rows(&self, columns: usize) -> Vec<Row> {
        let mut rows = Vec::with_capacity(self.lines.len());
        for line in 0..self.lines.len() {
            let chunks = wrap_chunks(&self.shown(line).text, columns);
            let last = chunks.len() - 1;
            rows.extend(chunks.into_iter().enumerate().map(|(i, range)| Row { line, range, last: i == last }));
        }
        rows
    }
}

#[cfg(test)]
#[path = "document_tests.rs"]
mod tests;
