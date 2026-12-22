use std::collections::VecDeque;
use std::io;

use unicode_segmentation::UnicodeSegmentation;

use crate::ansi::{Token, apply_sgr, hyperlink, tokens};
use crate::style::CursorShape;
use crate::text::{Line, Span, TextStyle, grapheme_width};
use crate::ui::Size;

/// Where the interface is written to.
pub trait Terminal {
    fn size(&self) -> Size;

    fn write(&mut self, data: &str) -> io::Result<()>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cell {
    /// Empty for the second half of a wide character.
    text: String,
    style: TextStyle,
}

impl Default for Cell {
    fn default() -> Self {
        Self { text: " ".into(), style: TextStyle::default() }
    }
}

/// A terminal in memory: what is written to it can be looked at as it would appear. For tests.
#[derive(Clone, Debug)]
pub struct VirtualTerminal {
    size: Size,
    rows: VecDeque<Vec<Cell>>,
    scrollback: Vec<Vec<Cell>>,
    row: usize,
    column: usize,
    /// The last column was just filled; the next character starts a new row.
    wrap: bool,
    style: TextStyle,
    cursor_shown: bool,
    shape: CursorShape,
    saved_screen: Option<VecDeque<Vec<Cell>>>,
    /// The start of something whose end hasn't come yet.
    pending: Vec<u8>,
    /// Everything that was ever written.
    pub written: String,
}

/// Whether an escape sequence has its end.
fn is_complete(sequence: &[u8]) -> bool {
    match sequence {
        [_, b'[', rest @ ..] => rest.iter().any(|byte| (0x40..=0x7e).contains(byte)),
        [_, b']', rest @ ..] => rest.contains(&0x07),
        sequence => sequence.len() > 1,
    }
}

impl VirtualTerminal {
    pub fn new(columns: usize, rows: usize) -> Self {
        let size = Size { columns, rows };
        Self {
            size,
            rows: blank_rows(size),
            scrollback: Vec::new(),
            row: 0,
            column: 0,
            wrap: false,
            style: TextStyle::default(),
            cursor_shown: true,
            shape: CursorShape::Block,
            saved_screen: None,
            pending: Vec::new(),
            written: String::new(),
        }
    }

    /// Takes in what a program wrote, in pieces that can end anywhere.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        let valid = match str::from_utf8(&self.pending) {
            // Bytes that will never be text are shown as such.
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => self.pending.len(),
        };
        let text = &self.pending[..valid];
        let ends = text.iter().rposition(|byte| *byte == 0x1b).filter(|start| !is_complete(&text[*start..]));
        let rest = self.pending.split_off(ends.unwrap_or(valid));
        let text = String::from_utf8_lossy(&std::mem::replace(&mut self.pending, rest)).into_owned();
        // Memory can always be written.
        let _ = self.write(&text);
    }

    /// Changes the size, without wrapping anew what is there.
    pub fn resize(&mut self, columns: usize, rows: usize) {
        self.size = Size { columns, rows };
        while self.rows.len() > rows {
            self.scrollback.extend(self.rows.pop_front());
            self.row = self.row.saturating_sub(1);
        }
        self.rows.resize(rows, Vec::new());
        for row in &mut self.rows {
            row.resize(columns, Cell::default());
        }
        self.row = self.row.min(rows - 1);
        self.column = self.column.min(columns - 1);
    }

    /// The visible rows.
    pub fn screen(&self) -> Vec<Line> {
        self.rows.iter().map(|row| to_line(row)).collect()
    }

    /// The text of the visible rows, without spaces at the end.
    pub fn text(&self) -> Vec<String> {
        self.screen().iter().map(|line| line.text().trim_end().to_owned()).collect()
    }

    /// The text of the rows that scrolled off the top.
    pub fn scrollback(&self) -> Vec<String> {
        self.scrollback.iter().map(|row| to_line(row).text().trim_end().to_owned()).collect()
    }

    /// Row and column of the cursor when it is visible.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        self.cursor_shown.then_some((self.row, self.column))
    }

    pub fn cursor_shape(&self) -> CursorShape {
        self.shape
    }

    fn scroll(&mut self) {
        if let Some(row) = self.rows.pop_front()
            && self.saved_screen.is_none()
        {
            self.scrollback.push(row);
        }
        self.rows.push_back(vec![Cell::default(); self.size.columns]);
        self.row = self.row.saturating_sub(1);
    }

    fn line_feed(&mut self) {
        self.wrap = false;
        if self.row + 1 == self.size.rows {
            self.scroll();
            self.row = self.size.rows - 1;
        } else {
            self.row += 1;
        }
    }

    fn put(&mut self, grapheme: &str) {
        let width = grapheme_width(grapheme);
        if width == 0 {
            let column = if self.wrap { self.column } else { self.column.saturating_sub(1) };
            self.rows[self.row][column].text.push_str(grapheme);
            return;
        }
        if self.wrap || self.column + width > self.size.columns {
            self.line_feed();
            self.column = 0;
        }
        for offset in 0..width.min(self.size.columns) {
            let text = if offset == 0 { grapheme.to_owned() } else { String::new() };
            self.rows[self.row][self.column + offset] = Cell { text, style: self.style.clone() };
        }
        self.column += width;
        if self.column >= self.size.columns {
            self.column = self.size.columns - 1;
            self.wrap = true;
        }
    }

    fn erase(&mut self, row: usize, columns: std::ops::Range<usize>) {
        let cell = Cell { style: TextStyle::default().under(self.style.bg), ..Cell::default() };
        self.rows[row][columns].fill(cell);
    }

    fn command(&mut self, params: &str, last: char) {
        let number = |index: usize| params.split(';').nth(index).and_then(|part| part.parse::<usize>().ok());
        let count = number(0).unwrap_or(1).max(1);
        let Size { columns, rows } = self.size;
        if last != 'm' {
            self.wrap = false;
        }
        match last {
            'A' => self.row = self.row.saturating_sub(count),
            'B' => self.row = (self.row + count).min(rows - 1),
            'C' => self.column = (self.column + count).min(columns - 1),
            'D' => self.column = self.column.saturating_sub(count),
            'G' => self.column = count.min(columns) - 1,
            'H' => {
                self.row = count.min(rows) - 1;
                self.column = number(1).unwrap_or(1).clamp(1, columns) - 1;
            }
            'J' => match number(0).unwrap_or(0) {
                0 => {
                    self.erase(self.row, self.column..columns);
                    (self.row + 1..rows).for_each(|row| self.erase(row, 0..columns));
                }
                3 => self.scrollback.clear(),
                _ => (0..rows).for_each(|row| self.erase(row, 0..columns)),
            },
            'K' => match number(0).unwrap_or(0) {
                0 => self.erase(self.row, self.column..columns),
                1 => self.erase(self.row, 0..self.column + 1),
                _ => self.erase(self.row, 0..columns),
            },
            'm' => apply_sgr(&mut self.style, params),
            'h' | 'l' => match params {
                "?25" => self.cursor_shown = last == 'h',
                "?1049" if last == 'h' => {
                    self.saved_screen = Some(std::mem::replace(&mut self.rows, blank_rows(self.size)));
                }
                "?1049" => {
                    if let Some(rows) = self.saved_screen.take() {
                        self.rows = rows;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

fn blank_rows(size: Size) -> VecDeque<Vec<Cell>> {
    vec![vec![Cell::default(); size.columns]; size.rows].into()
}

fn to_line(row: &[Cell]) -> Line {
    row.iter().map(|cell| Span::new(cell.text.clone(), cell.style.clone())).collect()
}

impl Terminal for VirtualTerminal {
    fn size(&self) -> Size {
        self.size
    }

    fn write(&mut self, data: &str) -> io::Result<()> {
        self.written.push_str(data);
        for token in tokens(data) {
            match token {
                Token::Text(text) => text.graphemes(true).for_each(|grapheme| self.put(grapheme)),
                Token::Control('\r') => (self.column, self.wrap) = (0, false),
                Token::Control('\n') => self.line_feed(),
                Token::Control('\t') => "   ".graphemes(true).for_each(|space| self.put(space)),
                Token::Control('\x08') => self.column = self.column.saturating_sub(1),
                Token::Csi { params, intermediates: "", last } => self.command(params, last),
                Token::Csi { params, intermediates: " ", last: 'q' } => {
                    self.shape = match params {
                        "3" | "4" => CursorShape::Underline,
                        "5" | "6" => CursorShape::Bar,
                        _ => CursorShape::Block,
                    }
                }
                Token::Osc(osc) => {
                    if let Some(address) = hyperlink(osc) {
                        self.style = std::mem::take(&mut self.style).linked(address);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
