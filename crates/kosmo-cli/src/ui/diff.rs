//! Differences between files, with line numbers, colours, and the changed words marked.

use kosmo_agent::{ChangeKind, FileChange};
use kosmo_tui::{CodeStyles, Highlighter, Line, RenderCx, Span, TextStyle, width};
use similar::{ChangeTag, TextDiff};

/// Longer lines are compared as a whole.
const MAX_WORDS_LINE: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Context,
    Added,
    Removed,
}

struct Row<'a> {
    kind: Kind,
    /// Where it is, in the new file unless it was removed.
    number: usize,
    text: &'a str,
    /// The parts that differ from the line it takes the place of, in columns.
    words: Vec<std::ops::Range<usize>>,
}

pub struct Styles {
    code: CodeStyles,
    added: TextStyle,
    added_strong: TextStyle,
    removed: TextStyle,
    removed_strong: TextStyle,
    faint: TextStyle,
}

impl Styles {
    pub fn new(cx: &RenderCx) -> Self {
        let code = CodeStyles {
            keyword: cx.part("keyword"),
            string: cx.part("string"),
            number: cx.part("number"),
            comment: cx.part("comment"),
            function: cx.part("function"),
            type_name: cx.part("type"),
            inserted: cx.part("inserted"),
            deleted: cx.part("deleted"),
        };
        Self {
            code,
            added: cx.part("added"),
            added_strong: cx.part("added-strong"),
            removed: cx.part("removed"),
            removed_strong: cx.part("removed-strong"),
            faint: cx.part("faint"),
        }
    }
}

/// `Edited src/a.rs +3 −1`, without the path when it is known already.
pub fn summary(change: &FileChange) -> String {
    let what = match &change.kind {
        ChangeKind::Created => "new, ",
        ChangeKind::Deleted => "deleted, ",
        ChangeKind::MovedTo(_) => "moved, ",
        ChangeKind::Changed => "",
    };
    match (change.added, change.removed) {
        (added, 0) => format!("{what}+{added}"),
        (0, removed) => format!("{what}−{removed}"),
        (added, removed) => format!("{what}+{added} −{removed}"),
    }
}

/// Draws the first `limit` lines, and tells how many there are.
pub fn draw(change: &FileChange, columns: usize, limit: usize, styles: &Styles) -> (Vec<Line>, usize) {
    let hunks = parse(&change.diff);
    let total: usize = hunks.iter().map(Vec::len).sum();
    let highest = hunks.iter().flatten().map(|row| row.number).max().unwrap_or(0);
    let digits = highest.max(1).ilog10() as usize + 1;
    let language = change.path.extension().and_then(|end| end.to_str()).unwrap_or_default();
    let mut lines = Vec::new();
    let mut left = limit;
    for (index, hunk) in hunks.iter().enumerate() {
        if left == 0 {
            break;
        }
        if index > 0 {
            lines.push(Line::styled(format!("{:>digits$} ⋮", ""), styles.faint.clone()));
        }
        let rows = &hunk[..hunk.len().min(left)];
        left -= rows.len();
        // Each side is read as a whole, since a comment can go over several lines.
        let read = |without: Kind| {
            let code: Vec<&str> = rows.iter().filter(|row| row.kind != without).map(|row| row.text).collect();
            Highlighter::default().highlight(&code.join("\n"), language, &styles.code).into_iter()
        };
        let (mut new, mut old) = (read(Kind::Removed), read(Kind::Added));
        for row in rows {
            let code = match row.kind {
                Kind::Context => {
                    old.next();
                    new.next()
                }
                Kind::Added => new.next(),
                Kind::Removed => old.next(),
            };
            let code = code.unwrap_or_else(|| Line::plain(row.text));
            draw_row(row, code, digits, columns, styles, &mut lines);
        }
    }
    (lines, total)
}

fn draw_row(row: &Row, code: Line, digits: usize, columns: usize, styles: &Styles, lines: &mut Vec<Line>) {
    let plain = TextStyle::default();
    let (sign, base, strong) = match row.kind {
        Kind::Context => (' ', &plain, &plain),
        Kind::Added => ('+', &styles.added, &styles.added_strong),
        Kind::Removed => ('−', &styles.removed, &styles.removed_strong),
    };
    let mut shown = Line::new();
    let mut at = 0;
    for word in &row.words {
        shown.append(code.slice(at..word.start).inside(base));
        shown.append(code.slice(word.clone()).inside(strong));
        at = word.end;
    }
    shown.append(code.slice(at..usize::MAX).inside(base));
    let gutter = digits + 3;
    for (index, part) in shown.wrap(columns.saturating_sub(gutter).max(1)).into_iter().enumerate() {
        let mut line = Line::new();
        let number = if index == 0 { format!("{:>digits$} ", row.number) } else { " ".repeat(digits + 1) };
        line.push(Span::new(number, styles.faint.clone()));
        line.push(Span::new(if index == 0 { format!("{sign} ") } else { "  ".to_owned() }, base.clone()));
        line.append(part);
        if row.kind != Kind::Context {
            line.pad(columns, base);
        }
        lines.push(line);
    }
}

fn parse(diff: &str) -> Vec<Vec<Row<'_>>> {
    let mut hunks: Vec<Vec<Row>> = Vec::new();
    let (mut old, mut new) = (0, 0);
    for line in diff.lines() {
        if let Some(head) = line.strip_prefix("@@ -") {
            let start = |text: Option<&str>| text?.split([',', ' ']).next()?.parse::<usize>().ok();
            old = start(Some(head)).unwrap_or(1);
            new = start(head.split_once('+').map(|(_, rest)| rest)).unwrap_or(1);
            hunks.push(Vec::new());
            continue;
        }
        let Some(hunk) = hunks.last_mut() else { continue };
        let row = |kind, number, text| Row { kind, number, text, words: Vec::new() };
        match line.as_bytes().first() {
            Some(b'+') => {
                hunk.push(row(Kind::Added, new, &line[1..]));
                new += 1;
            }
            Some(b'-') => {
                hunk.push(row(Kind::Removed, old, &line[1..]));
                old += 1;
            }
            Some(b'\\') => {}
            _ => {
                hunk.push(row(Kind::Context, new, line.get(1..).unwrap_or_default()));
                (old, new) = (old + 1, new + 1);
            }
        }
    }
    hunks.iter_mut().for_each(|hunk| mark_words(hunk));
    hunks
}

/// Compares the removed lines of a block with the added ones that follow, when there are as many.
fn mark_words(hunk: &mut [Row]) {
    let mut start = 0;
    while start < hunk.len() {
        let run = |from: usize, kind| hunk[from..].iter().take_while(|row| row.kind == kind).count();
        let removed = run(start, Kind::Removed);
        let added = run(start + removed, Kind::Added);
        if removed > 0 && removed == added {
            for index in start..start + removed {
                let (before, after) = compare(hunk[index].text, hunk[index + removed].text);
                hunk[index].words = before;
                hunk[index + removed].words = after;
            }
        }
        start += (removed + added).max(1);
    }
}

type Columns = Vec<std::ops::Range<usize>>;

fn compare(before: &str, after: &str) -> (Columns, Columns) {
    let (mut removed, mut added): (Columns, Columns) = Default::default();
    if before.len().max(after.len()) > MAX_WORDS_LINE {
        return (removed, added);
    }
    let diff = TextDiff::from_words(before, after);
    // Where little is the same, marking words only makes it harder to read.
    if diff.ratio() < 0.4 {
        return (removed, added);
    }
    let (mut old, mut new) = (0, 0);
    let mark = |columns: &mut Columns, at: usize, wide: usize| match columns.last_mut() {
        Some(last) if last.end == at => last.end += wide,
        _ => columns.push(at..at + wide),
    };
    for change in diff.iter_all_changes() {
        let wide = width(change.value());
        match change.tag() {
            ChangeTag::Equal => (old, new) = (old + wide, new + wide),
            ChangeTag::Delete => {
                mark(&mut removed, old, wide);
                old += wide;
            }
            ChangeTag::Insert => {
                mark(&mut added, new, wide);
                new += wide;
            }
        }
    }
    (removed, added)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "--- a\n+++ b\n@@ -8,4 +8,5 @@ fn x() {\n one\n-let a = 1;\n+let a = 2;\n two\n+three\n@@ -90 +91 @@\n-x\n+-- y\n\\ No newline at end of file\n";

    fn styles() -> Styles {
        let mark = |color| TextStyle::new().bg(color);
        Styles {
            code: CodeStyles::default(),
            added: mark(kosmo_tui::Color::GREEN),
            added_strong: mark(kosmo_tui::Color::CYAN),
            removed: mark(kosmo_tui::Color::RED),
            removed_strong: mark(kosmo_tui::Color::MAGENTA),
            faint: TextStyle::default(),
        }
    }

    fn change(diff: &str) -> FileChange {
        FileChange { path: "a.rs".into(), kind: ChangeKind::Changed, diff: diff.to_owned(), added: 3, removed: 2 }
    }

    #[test]
    fn shows_numbers_and_signs() {
        let (lines, total) = draw(&change(DIFF), 20, 100, &styles());
        let text: Vec<String> = lines.iter().map(|line| line.text().trim_end().to_owned()).collect();
        assert_eq!(
            text,
            [" 8   one", " 9 − let a = 1;", " 9 + let a = 2;", "10   two", "11 + three", "   ⋮", "90 − x", "91 + -- y"]
        );
        assert_eq!(total, 7);
        assert!(lines[1].width() == 20 && lines[0].width() < 20, "coloured lines are filled");
        assert_eq!(draw(&change(DIFF), 20, 2, &styles()).0.len(), 2);
    }

    #[test]
    fn marks_the_words_that_changed() {
        let (lines, _) = draw(&change(DIFF), 20, 100, &styles());
        let strong: Vec<&str> = lines[2]
            .spans()
            .iter()
            .filter(|span| span.style.bg == Some(kosmo_tui::Color::CYAN))
            .map(|span| span.text())
            .collect();
        assert_eq!(strong, ["2;"]);
        assert_eq!(compare("completely different", "nothing alike here"), Default::default());
    }

    #[test]
    fn long_lines_wrap_beside_their_number() {
        let (lines, _) = draw(&change("@@ -1 +1 @@\n+aaa bbb ccc"), 11, 9, &styles());
        let text: Vec<String> = lines.iter().map(|line| line.text().trim_end().to_owned()).collect();
        assert_eq!(text, ["1 + aaa bbb", "    ccc"]);
    }
}
