//! Markdown to styled lines.

use std::iter::Peekable;
use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TextMergeWithOffset};
use unicode_segmentation::UnicodeSegmentation;

use crate::highlight::{CodeStyles, Highlighter};
use crate::text::{Line, Span, TextStyle, grapheme_width, is_cjk, width};

/// Lists and quotes deeper than this are shown flat.
const MAX_DEPTH: usize = 32;
/// Words in tables longer than this may be cut to keep the columns balanced.
const TABLE_WORD: usize = 30;

/// How the parts of a document look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MarkdownStyles {
    pub heading: TextStyle,
    pub link: TextStyle,
    pub url: TextStyle,
    pub code: TextStyle,
    pub code_border: TextStyle,
    pub quote: TextStyle,
    pub quote_border: TextStyle,
    pub rule: TextStyle,
    pub bullet: TextStyle,
    pub table_border: TextStyle,
    pub table_head: TextStyle,
    pub strong: TextStyle,
    pub emphasis: TextStyle,
    pub strike: TextStyle,
    pub source: CodeStyles,
}

/// A block at the outermost level.
pub struct Block {
    /// Where it begins in the source.
    pub start: usize,
    pub lines: Vec<Line>,
}

pub fn render(source: &str, columns: usize, styles: &MarkdownStyles, highlighter: &mut Highlighter) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events = TextMergeWithOffset::new(Parser::new_ext(source, options).into_offset_iter()).peekable();
    let mut reader = Reader { source, events, styles, highlighter, depth: 0 };
    let mut blocks = Vec::new();
    while let Some((_, range)) = reader.events.peek() {
        let start = source[..range.start].rfind('\n').map_or(0, |end| end + 1);
        let lines = reader.block(columns.max(1), &TextStyle::default());
        blocks.push(Block { start, lines });
    }
    blocks
}

struct Reader<'a, I: Iterator<Item = (Event<'a>, Range<usize>)>> {
    source: &'a str,
    events: Peekable<I>,
    styles: &'a MarkdownStyles,
    highlighter: &'a mut Highlighter,
    depth: usize,
}

fn is_inline(event: &Event) -> bool {
    match event {
        Event::Start(tag) => {
            matches!(tag, Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. })
        }
        Event::End(_) | Event::Rule | Event::Html(_) => false,
        _ => true,
    }
}

impl<'a, I: Iterator<Item = (Event<'a>, Range<usize>)>> Reader<'a, I> {
    fn at_end(&mut self) -> bool {
        matches!(self.events.peek(), None | Some((Event::End(_), _)))
    }

    /// Reads one block. `outer` is the style of the text around it.
    fn block(&mut self, columns: usize, outer: &TextStyle) -> Vec<Line> {
        if self.events.peek().is_some_and(|(event, _)| is_inline(event)) {
            return self.text(columns, outer);
        }
        let Some((event, range)) = self.events.next() else { return Vec::new() };
        let Event::Start(tag) = event else {
            return match event {
                Event::Rule => vec![Line::styled("─".repeat(columns), self.styles.rule.clone())],
                _ => Vec::new(),
            };
        };
        self.depth += 1;
        let lines = match tag {
            _ if self.depth > MAX_DEPTH => self.flat(columns, outer),
            Tag::Heading { .. } => self.text(columns, &self.styles.heading.inside(outer)),
            Tag::BlockQuote(_) => self.quote(columns, outer),
            Tag::CodeBlock(kind) => self.code(&kind, range, columns),
            Tag::List(start) => self.list(start, columns, outer),
            Tag::Table(alignments) => self.table(&alignments, columns, outer),
            Tag::HtmlBlock => self.html(columns, outer),
            Tag::Paragraph => self.text(columns, outer),
            _ => self.blocks(columns, outer).concat(),
        };
        // The end of the block.
        self.events.next();
        self.depth -= 1;
        lines
    }

    /// Every block up to the end of the surrounding one, without those that show nothing.
    fn blocks(&mut self, columns: usize, outer: &TextStyle) -> Vec<Vec<Line>> {
        let mut blocks = Vec::new();
        while !self.at_end() {
            let lines = self.block(columns, outer);
            if !lines.is_empty() {
                blocks.push(lines);
            }
        }
        blocks
    }

    /// The text of everything inside a block, for nesting nobody can read anyway.
    fn flat(&mut self, columns: usize, outer: &TextStyle) -> Vec<Line> {
        let mut text = String::new();
        let mut open = 0;
        while let Some((event, _)) = self.events.next_if(|(event, _)| open > 0 || !matches!(event, Event::End(_))) {
            match event {
                Event::Start(_) => open += 1,
                Event::End(_) => open -= 1,
                Event::Text(part) | Event::Code(part) => text.push_str(&part),
                Event::SoftBreak | Event::HardBreak => text.push(' '),
                _ => {}
            }
        }
        Line::styled(text, outer.clone()).wrap(columns)
    }

    fn text(&mut self, columns: usize, outer: &TextStyle) -> Vec<Line> {
        let mut lines = vec![Line::new()];
        self.inline(outer, &mut lines);
        lines.into_iter().flat_map(|line| line.wrap(columns)).collect()
    }

    /// Reads inline elements up to the end of the surrounding element, or to the next block.
    fn inline(&mut self, style: &TextStyle, lines: &mut Vec<Line>) {
        // One space is enough where a comment was.
        let mut after_comment = false;
        while let Some((event, range)) = self.events.next_if(|(event, _)| is_inline(event)) {
            let mut push = |text: &str, style: TextStyle| {
                if let Some(line) = lines.last_mut() {
                    line.push(Span::new(text, style));
                }
            };
            match event {
                Event::Text(text) => {
                    let text = if after_comment { text.trim_start_matches([' ', '\t']) } else { &text };
                    after_comment = false;
                    for (part, is_url) in split_urls(text, style.link.is_none()) {
                        let style = if is_url { self.styles.link.inside(style).link(part) } else { style.clone() };
                        push(part, style);
                    }
                }
                Event::Code(code) => push(&code, self.styles.code.inside(style)),
                Event::InlineHtml(html) if html.starts_with("<!--") => {
                    after_comment =
                        lines.last().is_none_or(|line| line.is_empty() || line.text().ends_with([' ', '\t']));
                }
                Event::InlineHtml(html) if is_break(&html) => lines.push(Line::new()),
                Event::InlineHtml(html) => push(&html, self.styles.code.inside(style)),
                Event::SoftBreak | Event::HardBreak => lines.push(Line::new()),
                Event::Start(tag) => {
                    self.span(&tag, range, style, lines);
                    self.events.next();
                }
                _ => {}
            }
        }
    }

    fn span(&mut self, tag: &Tag<'a>, range: Range<usize>, style: &TextStyle, lines: &mut Vec<Line>) {
        self.depth += 1;
        let styles = self.styles;
        match tag {
            _ if self.depth > MAX_DEPTH * 2 => {
                let text = self.flat(usize::MAX, style);
                lines.extend(text);
            }
            Tag::Strong => self.inline(&styles.strong.inside(style), lines),
            Tag::Emphasis => self.inline(&styles.emphasis.inside(style), lines),
            // One tilde is more often "about" than a deletion.
            Tag::Strikethrough if !self.source[range.clone()].starts_with("~~") => {
                push(lines, "~", style);
                self.inline(style, lines);
                push(lines, "~", style);
            }
            Tag::Strikethrough => self.inline(&styles.strike.inside(style), lines),
            Tag::Link { link_type, dest_url, .. } => self.link(*link_type, dest_url, style, lines),
            Tag::Image { link_type, dest_url, .. } => self.link(*link_type, dest_url, style, lines),
            _ => self.inline(style, lines),
        }
        self.depth -= 1;
    }

    /// A link shows its address, unless that is its text: a text may claim to lead elsewhere.
    fn link(&mut self, kind: LinkType, url: &str, style: &TextStyle, lines: &mut Vec<Line>) {
        let (first, start) = (lines.len() - 1, lines.last().map_or(0, |line| line.text().len()));
        self.inline(&self.styles.link.inside(style).link(url), lines);
        let shown: Vec<String> = lines[first..].iter().map(Line::text).collect();
        let shown = shown.join("\n");
        let shown = &shown[start..];
        let same = matches!(kind, LinkType::Autolink | LinkType::Email)
            || shown == url
            || url.strip_prefix("mailto:").is_some_and(|address| address == shown);
        if !same && !url.is_empty() {
            push(lines, " ", style);
            push(lines, &format!("({url})"), &self.styles.url.inside(style));
        }
    }

    fn code(&mut self, kind: &CodeBlockKind, range: Range<usize>, columns: usize) -> Vec<Line> {
        let mut code = String::new();
        while let Some((Event::Text(text), _)) = self.events.next_if(|(event, _)| matches!(event, Event::Text(_))) {
            code.push_str(&text);
        }
        let mut code = code.trim_end_matches('\n');
        let mut language = "";
        if let CodeBlockKind::Fenced(info) = kind {
            language = info.split([' ', ',', '{']).next().unwrap_or_default();
            let ends_here = self.source.trim_end_matches('\n').len() <= range.end;
            code = if ends_here { without_partial_fence(code, &self.source[range], self.source) } else { code };
        }
        let border = Line::styled("─".repeat(columns), self.styles.code_border.clone());
        let mut lines = vec![border.clone()];
        let indent = if columns > 4 { "  " } else { "" };
        for line in self.highlighter.highlight(code, language, &self.styles.source) {
            for part in line.wrap(columns - indent.len()) {
                let mut line = Line::plain(indent);
                line.append(part);
                lines.push(line);
            }
        }
        lines.push(border);
        lines
    }

    fn html(&mut self, columns: usize, outer: &TextStyle) -> Vec<Line> {
        let mut html = String::new();
        while let Some((event, _)) = self.events.next_if(|(event, _)| !matches!(event, Event::End(_))) {
            if let Event::Html(part) | Event::Text(part) = event {
                html.push_str(&part);
            }
        }
        let html = visible_html(&html);
        let style = self.styles.code.inside(outer);
        let lines = html.split('\n').filter(|_| !html.is_empty());
        lines.flat_map(|line| Line::styled(line, style.clone()).wrap(columns)).collect()
    }

    fn quote(&mut self, columns: usize, outer: &TextStyle) -> Vec<Line> {
        let style = self.styles.quote.inside(outer);
        let lines = separate(self.blocks(columns.saturating_sub(2).max(1), &style), true);
        lines
            .into_iter()
            .map(|content| {
                let mut line = Line::styled("│ ", self.styles.quote_border.clone());
                line.append(content);
                line
            })
            .collect()
    }

    fn list(&mut self, start: Option<u64>, columns: usize, outer: &TextStyle) -> Vec<Line> {
        let mut number = start;
        let mut loose = false;
        let mut items = Vec::new();
        while let Some((Event::Start(Tag::Item), _)) =
            self.events.next_if(|(event, _)| matches!(event, Event::Start(Tag::Item)))
        {
            let mut marker = number.map_or("• ".to_owned(), |number| format!("{number}. "));
            let empty = self.at_end();
            // In a list with space between its items, their text is in paragraphs, and the checkbox with it.
            let paragraph = matches!(self.events.peek(), Some((Event::Start(Tag::Paragraph), _)));
            loose |= paragraph;
            if paragraph {
                self.events.next();
            }
            if let Some((Event::TaskListMarker(done), _)) =
                self.events.next_if(|(event, _)| matches!(event, Event::TaskListMarker(_)))
            {
                marker.push_str(if done { "[x] " } else { "[ ] " });
            }
            let indent = width(&marker);
            let room = columns.saturating_sub(indent).max(1);
            let mut parts = Vec::new();
            if paragraph {
                parts.push(self.text(room, outer));
                self.events.next();
            }
            parts.extend(self.blocks(room, outer));
            self.events.next();
            if empty {
                parts.push(vec![Line::new()]);
            }
            // An item with nothing but a comment is left out.
            if !parts.is_empty() {
                items.push((marker, indent, parts));
                number = number.map(|number| number.saturating_add(1));
            }
        }
        let items = items.into_iter().map(|(marker, indent, parts)| {
            let lines = separate(parts, loose).into_iter().enumerate();
            lines
                .map(|(index, content)| {
                    let mut line = Line::new();
                    match index {
                        0 => line.push(Span::new(&marker, self.styles.bullet.inside(outer))),
                        _ => line.space(indent, &TextStyle::default()),
                    }
                    line.append(content);
                    line
                })
                .collect()
        });
        separate(items.collect(), loose)
    }

    fn table(&mut self, alignments: &[Alignment], columns: usize, outer: &TextStyle) -> Vec<Line> {
        let mut rows: Vec<Vec<Vec<Line>>> = Vec::new();
        while !self.at_end() {
            let head = matches!(self.events.next(), Some((Event::Start(Tag::TableHead), _)));
            let style = if head { self.styles.table_head.inside(outer) } else { outer.clone() };
            let mut cells = Vec::new();
            while !self.at_end() {
                self.events.next();
                let mut lines = vec![Line::new()];
                self.inline(&style, &mut lines);
                cells.push(lines);
                self.events.next();
            }
            rows.push(cells);
            self.events.next();
        }
        let border = self.styles.table_border.inside(outer);
        let Some(widths) = column_widths(&rows, alignments.len(), columns) else {
            // Too narrow for a table.
            let row_text = |cells: Vec<Vec<Line>>| {
                let mut line = Line::new();
                for (index, part) in cells.into_iter().map(|cell| join(cell, " ")).enumerate() {
                    if index > 0 {
                        line.push(Span::new(" | ", border.clone()));
                    }
                    line.append(part);
                }
                line.wrap(columns)
            };
            return rows.into_iter().flat_map(row_text).collect();
        };
        let edge = |left: &str, middle: &str, right: &str| {
            let cells: Vec<String> = widths.iter().map(|width| "─".repeat(width + 2)).collect();
            Line::styled(format!("{left}{}{right}", cells.join(middle)), border.clone())
        };
        let mut out = vec![edge("┌", "┬", "┐")];
        for (index, cells) in rows.into_iter().enumerate() {
            let cells: Vec<Vec<Line>> = widths
                .iter()
                .zip(cells.into_iter().chain(std::iter::repeat_with(Vec::new)))
                .map(|(width, cell)| cell.into_iter().flat_map(|line| line.wrap(*width)).collect())
                .collect();
            for row in 0..cells.iter().map(Vec::len).max().unwrap_or(0) {
                let mut line = Line::styled("│", border.clone());
                for ((cell, width), alignment) in cells.iter().zip(&widths).zip(alignments) {
                    let content = cell.get(row).cloned().unwrap_or_default();
                    let room = width.saturating_sub(content.width());
                    let before = match alignment {
                        Alignment::Right => room,
                        Alignment::Center => room / 2,
                        _ => 0,
                    };
                    line.space(1 + before, &TextStyle::default());
                    line.append(content);
                    line.space(room - before + 1, &TextStyle::default());
                    line.push(Span::new("│", border.clone()));
                }
                out.push(line);
            }
            if index == 0 {
                out.push(edge("├", "┼", "┤"));
            }
        }
        out.push(edge("└", "┴", "┘"));
        out
    }
}

fn push(lines: &mut [Line], text: &str, style: &TextStyle) {
    if let Some(line) = lines.last_mut() {
        line.push_str(text, style);
    }
}

fn separate(blocks: Vec<Vec<Line>>, blank: bool) -> Vec<Line> {
    let mut lines = Vec::new();
    for block in blocks {
        if blank && !lines.is_empty() {
            lines.push(Line::new());
        }
        lines.extend(block);
    }
    lines
}

fn join(lines: Vec<Line>, separator: &str) -> Line {
    let mut joined = Line::new();
    for (index, line) in lines.into_iter().enumerate() {
        if index > 0 {
            joined.push(Span::plain(separator));
        }
        joined.append(line);
    }
    joined
}

fn is_break(html: &str) -> bool {
    matches!(html.to_ascii_lowercase().replace(' ', "").as_str(), "<br>" | "<br/>")
}

fn visible_html(html: &str) -> String {
    let html = html.trim();
    let lower = html.to_ascii_lowercase();
    // In these, a comment is not one.
    if ["<script", "<pre", "<style", "<textarea"].iter().any(|tag| lower.starts_with(tag)) {
        return html.to_owned();
    }
    let mut out = String::new();
    let mut rest = html;
    while let Some((before, comment)) = rest.split_once("<!--") {
        match comment.split_once("-->") {
            Some((_, after)) => {
                out.push_str(before);
                rest = after;
            }
            // One that is still being written.
            None if html.starts_with("<!--") => rest = before,
            None => break,
        }
    }
    (out + rest).trim().to_owned()
}

/// While code is being written, its last line may be the start of the fence that closes it.
fn without_partial_fence<'a>(code: &'a str, block: &str, source: &str) -> &'a str {
    let block = block.trim_start_matches([' ', '\t']);
    let Some(char) = block.chars().next().filter(|char| matches!(char, '`' | '~')) else { return code };
    let fence = block.chars().take_while(|next| *next == char).count();
    let (before, last) = code.rsplit_once('\n').unwrap_or(("", code));
    let partial = !last.is_empty() && last.len() < fence && last.chars().all(|next| next == char);
    // When the source goes on after it, or ends in the complete fence, it is code.
    let at_end = source.len() - source.trim_end_matches(char).len();
    if partial && at_end == last.len() { before } else { code }
}

/// Splits off web addresses that are written without any markup.
fn split_urls(text: &str, look: bool) -> Vec<(&str, bool)> {
    let mut parts = Vec::new();
    let mut rest = text;
    let mut searched = 0;
    while let Some(found) = look.then(|| rest[searched..].find("http")).flatten() {
        let start = searched + found;
        let url = &rest[start..];
        let inside_word = rest[..start].chars().next_back().is_some_and(char::is_alphanumeric);
        if inside_word || !(url.starts_with("http://") || url.starts_with("https://")) {
            searched = start + 4;
            continue;
        }
        let end = url.find(|char: char| char.is_whitespace() || "<>\"`".contains(char)).unwrap_or(url.len());
        let mut url = &url[..end];
        // Punctuation at the end belongs to the sentence; so does a bracket that was opened before the address.
        while let Some(last) = url.chars().next_back() {
            let unmatched = last == ')' && url.matches(')').count() > url.matches('(').count();
            if !unmatched && !".,;:!?'*_]}".contains(last) {
                break;
            }
            url = &url[..url.len() - last.len_utf8()];
        }
        if url.ends_with("//") {
            searched = start + url.len();
            continue;
        }
        parts.push((&rest[..start], false));
        parts.push((url, true));
        rest = &rest[start + url.len()..];
        searched = 0;
    }
    parts.push((rest, false));
    parts
}

/// The width for every column of a table that has to fit in `available`, or none when it cannot.
fn column_widths(rows: &[Vec<Vec<Line>>], count: usize, available: usize) -> Option<Vec<usize>> {
    let available = available.checked_sub(3 * count + 1)?;
    let widest = |measure: &dyn Fn(&Line) -> usize| -> Vec<usize> {
        let cells = |column: usize| rows.iter().filter_map(move |row| row.get(column)).flatten();
        (0..count).map(|column| cells(column).map(measure).max().unwrap_or(1).max(1)).collect()
    };
    let sum = |widths: &[usize]| widths.iter().sum::<usize>();
    let natural = widest(&Line::width);
    if sum(&natural) <= available {
        return Some(natural);
    }
    let least = widest(&|line| line.text().graphemes(true).map(grapheme_width).max().unwrap_or(1));
    if sum(&least) > available {
        return None;
    }
    let words = widest(&|line| longest_word(&line.text()).min(TABLE_WORD));
    Some(if sum(&words) <= available { grow(words, &natural, available) } else { shrink(words, &least, available) })
}

fn longest_word(text: &str) -> usize {
    let words = text.split([' ', '\t']);
    words
        .flat_map(|word| {
            let mut widths = vec![0];
            for grapheme in word.graphemes(true) {
                match widths.last_mut() {
                    Some(last) if !is_cjk(grapheme) => *last += grapheme_width(grapheme),
                    _ => widths.extend([grapheme_width(grapheme), 0]),
                }
            }
            widths
        })
        .max()
        .unwrap_or(0)
}

/// Shares out the room that is left, more to the columns that need more.
fn grow(mut widths: Vec<usize>, wanted: &[usize], available: usize) -> Vec<usize> {
    let used: usize = widths.iter().sum();
    let missing = wanted.iter().sum::<usize>() - used;
    for (width, wanted) in widths.iter_mut().zip(wanted) {
        *width += (wanted - *width) * (available - used) / missing.max(1);
    }
    let mut left = available - widths.iter().sum::<usize>();
    for (width, wanted) in widths.iter_mut().zip(wanted) {
        if left > 0 && *width < *wanted {
            *width += 1;
            left -= 1;
        }
    }
    widths
}

/// Takes room from the widest columns first.
fn shrink(mut widths: Vec<usize>, least: &[usize], mut available: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by_key(|index| widths[*index]);
    let count = order.len();
    for (done, index) in order.into_iter().enumerate() {
        widths[index] = widths[index].min(available / (count - done)).max(least[index]);
        available = available.saturating_sub(widths[index]);
    }
    widths
}
