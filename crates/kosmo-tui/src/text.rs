//! Styled text: spans and lines measured in terminal columns.
//!
//! Text is cleaned when it enters a [`Span`]: control characters, including the escape that starts terminal commands,
//! can't get in, so nothing a model, a file or a program prints can take over the terminal.

use std::borrow::Cow;
use std::fmt::Write;
use std::ops::Range;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::ansi::{Token, apply_sgr, hyperlink, tokens};
use crate::color::{Color, ColorDepth};

/// Columns a tab takes.
pub const TAB_WIDTH: usize = 3;

const TAB: &str = "   ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Attr {
    Bold = 1,
    Dim = 2,
    Italic = 4,
    Underline = 8,
    Strike = 16,
    Reverse = 32,
}

/// How text looks. Whatever isn't set comes from the text's surroundings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextStyle {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub link: Option<Arc<str>>,
    known: u8,
    on: u8,
}

impl TextStyle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fg(mut self, color: Color) -> Self {
        self.fg = Some(color);
        self
    }

    pub fn bg(mut self, color: Color) -> Self {
        self.bg = Some(color);
        self
    }

    pub fn with(mut self, attr: Attr) -> Self {
        self.set(attr, Some(true));
        self
    }

    pub fn bold(self) -> Self {
        self.with(Attr::Bold)
    }

    pub fn dim(self) -> Self {
        self.with(Attr::Dim)
    }

    pub fn italic(self) -> Self {
        self.with(Attr::Italic)
    }

    pub fn underline(self) -> Self {
        self.with(Attr::Underline)
    }

    pub fn strike(self) -> Self {
        self.with(Attr::Strike)
    }

    pub fn reverse(self) -> Self {
        self.with(Attr::Reverse)
    }

    /// Makes the text a link. Addresses with anything but printable ASCII are ignored.
    pub fn link(mut self, address: &str) -> Self {
        self.link = link_target(address);
        self
    }

    pub(crate) fn linked(mut self, address: Option<&str>) -> Self {
        self.link = address.and_then(link_target);
        self
    }

    /// The background alone, as erasing leaves it.
    pub(crate) fn under(mut self, background: Option<Color>) -> Self {
        self.bg = background;
        self
    }

    pub fn set(&mut self, attr: Attr, value: Option<bool>) {
        let bit = attr as u8;
        self.known = if value.is_some() { self.known | bit } else { self.known & !bit };
        self.on = if value == Some(true) { self.on | bit } else { self.on & !bit };
    }

    pub fn get(&self, attr: Attr) -> Option<bool> {
        (self.known & attr as u8 != 0).then_some(self.on & attr as u8 != 0)
    }

    pub fn is(&self, attr: Attr) -> bool {
        self.on & attr as u8 != 0
    }

    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// This style with everything it leaves open taken from `outer`.
    pub fn inside(&self, outer: &Self) -> Self {
        Self {
            fg: self.fg.or(outer.fg),
            bg: self.bg.or(outer.bg),
            link: self.link.clone().or_else(|| outer.link.clone()),
            known: self.known | outer.known,
            on: self.on | (outer.on & !self.known),
        }
    }

    fn write_sgr(&self, depth: ColorDepth, out: &mut String) {
        out.push_str("\x1b[0");
        let codes = [
            (Attr::Bold, 1),
            (Attr::Dim, 2),
            (Attr::Italic, 3),
            (Attr::Underline, 4),
            (Attr::Reverse, 7),
            (Attr::Strike, 9),
        ];
        for (attr, code) in codes {
            if self.is(attr) {
                let _ = write!(out, ";{code}");
            }
        }
        for (color, background) in [(self.fg, false), (self.bg, true)] {
            if let Some(color) = color.and_then(|color| color.at(depth)) {
                color.write_sgr(background, out);
            }
        }
        out.push('m');
    }
}

fn link_target(address: &str) -> Option<Arc<str>> {
    (!address.is_empty() && address.bytes().all(|byte| (0x21..=0x7e).contains(&byte))).then(|| address.into())
}

/// Characters that would act on the terminal or reorder the text around them.
fn is_unsafe(char: char) -> bool {
    char.is_control() || matches!(char, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}')
}

/// `text` without control characters and with tabs as spaces.
pub fn clean(text: &str) -> Cow<'_, str> {
    if !text.chars().any(is_unsafe) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for char in text.chars() {
        match char {
            '\t' => out.push_str(TAB),
            char if is_unsafe(char) => {}
            char => out.push(char),
        }
    }
    Cow::Owned(out)
}

/// Columns `text` takes, tabs included.
pub fn width(text: &str) -> usize {
    if text.bytes().all(|byte| (0x20..0x7f).contains(&byte)) {
        return text.len();
    }
    text.graphemes(true).map(grapheme_width).sum()
}

pub(crate) fn grapheme_width(grapheme: &str) -> usize {
    match grapheme.as_bytes() {
        b"\t" => TAB_WIDTH,
        [byte] => usize::from((0x20..0x7f).contains(byte)),
        _ if grapheme.chars().all(char::is_control) => 0,
        // Two columns is the most a terminal gives one character, however many joined emoji it is made of.
        _ => grapheme.width().min(2),
    }
}

/// A run of text in one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    text: String,
    pub style: TextStyle,
}

impl Span {
    pub fn new(text: impl Into<String>, style: TextStyle) -> Self {
        let mut text = text.into();
        if let Cow::Owned(cleaned) = clean(&text) {
            text = cleaned;
        }
        Self { text, style }
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self::new(text, TextStyle::default())
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

/// One row of styled text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    spans: Vec<Span>,
    width: usize,
}

impl Line {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self::styled(text, TextStyle::default())
    }

    pub fn styled(text: impl Into<String>, style: TextStyle) -> Self {
        let mut line = Self::new();
        line.push(Span::new(text, style));
        line
    }

    pub fn blank(columns: usize) -> Self {
        let mut line = Self::new();
        line.pad(columns, &TextStyle::default());
        line
    }

    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// Columns the line takes.
    pub fn width(&self) -> usize {
        self.width
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    pub fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }

    pub fn push(&mut self, span: Span) {
        self.width += width(&span.text);
        self.push_measured(span);
    }

    fn push_measured(&mut self, span: Span) {
        if span.text.is_empty() {
            return;
        }
        match self.spans.last_mut() {
            Some(last) if last.style == span.style => last.text.push_str(&span.text),
            _ => self.spans.push(span),
        }
    }

    pub fn push_str(&mut self, text: &str, style: &TextStyle) {
        self.push(Span::new(text, style.clone()));
    }

    pub fn append(&mut self, other: Self) {
        self.width += other.width;
        for span in other.spans {
            self.push_measured(span);
        }
    }

    /// Adds `columns` spaces.
    pub fn space(&mut self, columns: usize, style: &TextStyle) {
        self.width += columns;
        self.push_measured(Span { text: " ".repeat(columns), style: style.clone() });
    }

    /// Fills the line with spaces up to `columns`.
    pub fn pad(&mut self, columns: usize, style: &TextStyle) {
        self.space(columns.saturating_sub(self.width), style);
    }

    /// Puts the line inside `outer`: whatever a span leaves open comes from there.
    pub fn inside(mut self, outer: &TextStyle) -> Self {
        if !outer.is_plain() {
            for span in &mut self.spans {
                span.style = span.style.inside(outer);
            }
        }
        self
    }

    fn slice_bytes(&self, range: Range<usize>) -> Self {
        let mut line = Self::new();
        let mut start = 0;
        for span in &self.spans {
            let end = start + span.text.len();
            let (from, to) = (range.start.max(start), range.end.min(end));
            if from < to {
                line.push(Span { text: span.text[from - start..to - start].to_owned(), style: span.style.clone() });
            }
            start = end;
        }
        line
    }

    /// The part of the line in `columns`. A wide character cut in half becomes a space.
    pub fn slice(&self, columns: Range<usize>) -> Self {
        if columns.start == 0 && columns.end >= self.width {
            return self.clone();
        }
        let mut line = Self::new();
        let mut column = 0;
        for span in &self.spans {
            let mut text = String::new();
            for grapheme in span.text.graphemes(true) {
                let (from, to) = (column, column + grapheme_width(grapheme));
                column = to;
                if from >= columns.start && to <= columns.end && (to > from || from < columns.end) {
                    text.push_str(grapheme);
                } else {
                    let shown = to.min(columns.end).saturating_sub(from.max(columns.start));
                    text.push_str(&" ".repeat(shown));
                }
            }
            line.push(Span { text, style: span.style.clone() });
            if column >= columns.end {
                break;
            }
        }
        line
    }

    /// The line cut to `columns`, ending in `ellipsis` when something was cut.
    pub fn truncate(self, columns: usize, ellipsis: &str) -> Self {
        if self.width <= columns {
            return self;
        }
        let room = columns.saturating_sub(width(ellipsis));
        if room == 0 {
            return if ellipsis.is_empty() { Self::new() } else { Self::plain(ellipsis).truncate(columns, "") };
        }
        let mut line = self.prefix(room);
        let style = line.spans.last().map(|span| TextStyle { link: None, ..span.style.clone() }).unwrap_or_default();
        line.push(Span::new(ellipsis, style));
        line
    }

    /// The characters that fit completely in `columns`.
    fn prefix(&self, columns: usize) -> Self {
        let mut line = Self::new();
        for span in &self.spans {
            let mut end = 0;
            let mut used = 0;
            for (index, grapheme) in span.text.grapheme_indices(true) {
                let size = grapheme_width(grapheme);
                if line.width + used + size > columns {
                    line.push(Span { text: span.text[..end].to_owned(), style: span.style.clone() });
                    return line;
                }
                used += size;
                end = index + grapheme.len();
            }
            line.push(span.clone());
        }
        line
    }

    /// Breaks the line at spaces, and between Chinese, Japanese and Korean characters, so that every part fits in
    /// `columns`. Longer words are cut.
    pub fn wrap(self, columns: usize) -> Vec<Self> {
        if columns == 0 || self.width <= columns {
            return vec![self];
        }
        let text = self.text();
        wrap_ranges(&text, columns)
            .into_iter()
            .map(|range| {
                let line = self.slice_bytes(range);
                if line.width > columns { Self::new() } else { line }
            })
            .collect()
    }

    /// Reads a program's output, keeping its colours and links and dropping every other terminal command.
    pub fn from_ansi(text: &str) -> Vec<Self> {
        let mut lines = Vec::new();
        let mut line = Self::new();
        let mut style = TextStyle::default();
        let mut returned = false;
        for token in tokens(text) {
            match token {
                Token::Text(text) => {
                    // A carriage return alone starts the same line over, as progress bars do.
                    if std::mem::take(&mut returned) {
                        line = Self::new();
                    }
                    line.push(Span::new(text, style.clone()));
                }
                Token::Control('\t') => line.push(Span { text: TAB.into(), style: style.clone() }),
                Token::Control('\n') => {
                    returned = false;
                    lines.push(std::mem::take(&mut line));
                }
                Token::Control('\r') => returned = true,
                Token::Csi { params, intermediates: "", last: 'm' } => apply_sgr(&mut style, params),
                Token::Osc(osc) => {
                    if let Some(address) = hyperlink(osc) {
                        style.link = address.and_then(link_target);
                    }
                }
                _ => {}
            }
        }
        if !line.is_empty() || lines.is_empty() {
            lines.push(line);
        }
        lines
    }

    /// Adds the line to `out` as the terminal reads it, leaving no style behind.
    pub fn write_ansi(&self, depth: ColorDepth, out: &mut String) {
        let plain = TextStyle::default();
        let mut current = &plain;
        for span in &self.spans {
            if span.style != *current {
                if span.style.link != current.link {
                    let _ = write!(out, "\x1b]8;;{}\x1b\\", span.style.link.as_deref().unwrap_or_default());
                }
                span.style.write_sgr(depth, out);
                current = &span.style;
            }
            out.push_str(&span.text);
        }
        if current.link.is_some() {
            out.push_str("\x1b]8;;\x1b\\");
        }
        if !current.is_plain() {
            out.push_str("\x1b[0m");
        }
    }

    pub fn to_ansi(&self) -> String {
        let mut out = String::new();
        self.write_ansi(ColorDepth::True, &mut out);
        out
    }
}

impl From<&str> for Line {
    fn from(text: &str) -> Self {
        Self::plain(text)
    }
}

impl From<String> for Line {
    fn from(text: String) -> Self {
        Self::plain(text)
    }
}

impl From<Span> for Line {
    fn from(span: Span) -> Self {
        let mut line = Self::new();
        line.push(span);
        line
    }
}

impl<const N: usize> From<[Span; N]> for Line {
    fn from(spans: [Span; N]) -> Self {
        spans.into_iter().collect()
    }
}

impl FromIterator<Span> for Line {
    fn from_iter<T: IntoIterator<Item = Span>>(spans: T) -> Self {
        let mut line = Self::new();
        for span in spans {
            line.push(span);
        }
        line
    }
}

/// Splits at every kind of line break, keeping empty lines.
pub fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(end) = text.find(['\n', '\r']) else {
            rest = None;
            return Some(text);
        };
        let skip = if text[end..].starts_with("\r\n") { 2 } else { 1 };
        rest = Some(&text[end + skip..]);
        Some(&text[..end])
    })
}

/// Wraps plain text in one style.
pub fn wrap_text(text: &str, columns: usize, style: &TextStyle) -> Vec<Line> {
    split_lines(text).flat_map(|line| Line::styled(line, style.clone()).wrap(columns)).collect()
}

/// Whether text may break before and after `grapheme` without a space.
pub(crate) fn is_cjk(grapheme: &str) -> bool {
    grapheme.chars().next().is_some_and(|char| {
        matches!(char,
            '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{2fd5}' | '\u{3005}' | '\u{3007}' | '\u{3021}'..='\u{3029}'
            | '\u{3038}'..='\u{303b}' | '\u{3041}'..='\u{3096}' | '\u{309d}'..='\u{309f}' | '\u{30a1}'..='\u{30fa}'
            | '\u{30fd}'..='\u{318e}' | '\u{31a0}'..='\u{31bf}' | '\u{31f0}'..='\u{31ff}' | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}' | '\u{a960}'..='\u{a97c}' | '\u{ac00}'..='\u{d7fb}' | '\u{f900}'..='\u{faff}'
            | '\u{ff66}'..='\u{ff9d}' | '\u{20000}'..='\u{3ffff}')
    })
}

fn is_space(grapheme: &str) -> bool {
    grapheme == " " || grapheme == "\t"
}

struct Word {
    range: Range<usize>,
    width: usize,
    space: bool,
}

fn words(text: &str) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let mut after_cjk = false;
    for (start, grapheme) in text.grapheme_indices(true) {
        let (space, cjk) = (is_space(grapheme), is_cjk(grapheme));
        let end = start + grapheme.len();
        let size = grapheme_width(grapheme);
        match words.last_mut() {
            Some(word) if word.space == space && !cjk && !after_cjk => {
                word.range.end = end;
                word.width += size;
            }
            _ => words.push(Word { range: start..end, width: size, space }),
        }
        after_cjk = cjk;
    }
    words
}

fn trimmed(text: &str, range: Range<usize>) -> Range<usize> {
    range.start..range.start + text[range].trim_end_matches([' ', '\t']).len()
}

fn wrap_ranges(text: &str, columns: usize) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut current = 0..0;
    let mut used = 0;
    for word in words(text) {
        if word.width > columns && !word.space {
            if !current.is_empty() {
                lines.push(trimmed(text, current));
            }
            current = word.range.start..word.range.start;
            used = 0;
            for (start, grapheme) in text[word.range.clone()].grapheme_indices(true) {
                let start = word.range.start + start;
                let size = grapheme_width(grapheme);
                if used + size > columns && !current.is_empty() {
                    lines.push(current);
                    current = start..start;
                    used = 0;
                }
                current.end = start + grapheme.len();
                used += size;
            }
        } else if used + word.width > columns && used > 0 {
            lines.push(trimmed(text, current));
            (current, used) =
                if word.space { (word.range.end..word.range.end, 0) } else { (word.range.clone(), word.width) };
        } else {
            current = if current.is_empty() { word.range } else { current.start..word.range.end };
            used += word.width;
        }
    }
    if !current.is_empty() {
        lines.push(trimmed(text, current));
    }
    if lines.is_empty() {
        lines.push(0..0);
    }
    lines
}

/// Splits `text` into parts of at most `columns` that together are the whole text, as an editor needs: spaces stay
/// at the end of the part they follow.
pub fn wrap_chunks(text: &str, columns: usize) -> Vec<Range<usize>> {
    if columns == 0 || width(text) <= columns {
        return std::iter::once(0..text.len()).collect();
    }
    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut used = 0;
    let mut chance: Option<(usize, usize)> = None;
    for (index, (offset, grapheme)) in graphemes.iter().enumerate() {
        let size = grapheme_width(grapheme);
        if used + size > columns {
            if let Some((at, before)) = chance.take() {
                chunks.push(start..at);
                start = at;
                used -= before;
            }
            if used + size > columns && start < *offset {
                chunks.push(start..*offset);
                start = *offset;
                used = 0;
            }
        }
        used += size;
        let Some((next_offset, next)) = graphemes.get(index + 1) else { continue };
        if !is_space(next) && (is_space(grapheme) || is_cjk(grapheme) || is_cjk(next)) {
            chance = Some((*next_offset, used));
        }
    }
    chunks.push(start..text.len());
    chunks
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
