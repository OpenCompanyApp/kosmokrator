//! Most cases are from Symfony's `MarkdownTest`.

use std::time::Instant;

use kosmo_tui::widgets::Markdown;
use kosmo_tui::{Attr, Color, Handle, Line, Size, Span, Style, StyleSheet, Ui};

fn ui(markdown: &str) -> (Ui<()>, Handle<Markdown>) {
    let mut ui = Ui::new(StyleSheet::defaults());
    let handle = ui.add(ui.root(), Markdown::new(markdown));
    (ui, handle)
}

fn lines(markdown: &str, columns: usize) -> Vec<Line> {
    let (mut ui, _) = ui(markdown);
    ui.frame(Size { columns, rows: 24 }, Instant::now()).lines.iter().cloned().collect()
}

fn show(markdown: &str, columns: usize) -> Vec<String> {
    let lines = lines(markdown, columns);
    for line in &lines {
        assert!(line.width() <= columns, "{:?} is wider than {columns}", line.text());
    }
    lines.iter().map(|line| line.text().trim_end().to_owned()).collect()
}

fn span<'a>(lines: &'a [Line], text: &str) -> &'a Span {
    let found = lines.iter().flat_map(Line::spans).find(|span| span.text().contains(text));
    found.unwrap_or_else(|| panic!("no {text:?} in {lines:?}"))
}

#[test]
fn shows_the_usual_elements() {
    for (markdown, expected) in [
        ("", vec![]),
        ("Hello\nWorld", vec!["Hello", "World"]),
        ("# Heading\ntext", vec!["Heading", "", "text"]),
        ("> a quote\n>\n> more", vec!["│ a quote", "│", "│ more"]),
        ("---", vec!["────────────────────"]),
        ("| A | B |\n| - | - |\n| 1 | 2 |", vec!["┌───┬───┐", "│ A │ B │", "├───┼───┤", "│ 1 │ 2 │", "└───┴───┘"]),
        (
            "| A | Bb |\n| -: | :-: |\n| 1<br>22 | 2 |",
            vec!["┌────┬────┐", "│  A │ Bb │", "├────┼────┤", "│  1 │ 2  │", "│ 22 │    │", "└────┴────┘"],
        ),
        ("| a | b |\n|---|---|\n| 1 |", vec!["┌───┬───┐", "│ a │ b │", "├───┼───┤", "│ 1 │   │", "└───┴───┘"]),
    ] {
        assert_eq!(show(markdown, 20), expected, "{markdown:?}");
    }
}

#[test]
fn styles_nest() {
    let lines = lines("# Use `foo` now\n\n> a *b* **c `d`** e\n\n~~gone~~ 5~10 and 20~30", 60);
    assert_eq!(span(&lines, "now").style.fg, Some(Color::CYAN));
    assert_eq!(span(&lines, "foo").style.fg, Some(Color::YELLOW));
    assert!(span(&lines, "foo").style.is(Attr::Bold));
    assert!(span(&lines, " e").style.is(Attr::Italic));
    assert!(span(&lines, "d").style.is(Attr::Bold) && span(&lines, "d").style.is(Attr::Italic));
    assert!(span(&lines, "gone").style.is(Attr::Strike));
    assert!(!span(&lines, "5~10 and 20~30").style.is(Attr::Strike));
}

#[test]
fn link_addresses_are_shown_once() {
    for (markdown, expected) in [
        ("See https://example.com for more", "See https://example.com for more"),
        ("See <https://example.com> for more", "See https://example.com for more"),
        ("Ask <me@example.com> for more", "Ask me@example.com for more"),
        ("[https://example.com](https://example.com)", "https://example.com"),
        ("[https://**example**.com](https://example.com)", "https://example.com"),
        ("[Click here](https://example.com)", "Click here (https://example.com)"),
        ("[https://example.com](https://example.org)", "https://example.com (https://example.org)"),
        ("![Picture](a.png)", "Picture (a.png)"),
    ] {
        assert_eq!(show(markdown, 80), [expected]);
    }
}

#[test]
fn bare_addresses_are_links() {
    for (text, address) in [
        ("See https://example.com/a_b?c=d&e, or", "https://example.com/a_b?c=d&e"),
        ("(https://example.com/a_(b))", "https://example.com/a_(b)"),
        ("<b>https://example.com</b>.", "https://example.com"),
        ("https://https://example.com!", "https://https://example.com"),
    ] {
        let lines = lines(text, 80);
        let links: Vec<_> = lines[0].spans().iter().filter_map(|span| span.style.link.as_deref()).collect();
        assert_eq!(links, [address], "{text}");
    }
    for text in ["http and https://", "xhttps://example.com", "`https://example.com`"] {
        assert!(lines(text, 80)[0].spans().iter().all(|span| span.style.link.is_none()), "{text}");
    }
}

#[test]
fn control_characters_written_as_entities_are_dropped() {
    for markdown in [
        "a &#27;]0;title&#7; b",
        "a &#x1b;]0;title&#x7; b",
        "a &#x9d;]0;title&#x9c; b",
        "# &#27;]0;title&#7;",
        "[&#27;]0;title&#7;](https://example.com)",
        "![&#27;]0;title&#7;](https://example.com)",
        "[x](https://example.com/&#27;]0;title&#7;)",
        "| a |\n|---|\n| &#27;]0;title&#7; |",
        "``` &#27;]0;title&#7;\n]0;title\n```",
        "`\u{1b}]0;title\u{7}`",
        "<b \u{1b}]0;title\u{7}>",
    ] {
        let text: String = lines(markdown, 60).iter().map(Line::text).collect();
        assert!(text.contains("]0;title"), "{text:?}");
        assert!(!text.chars().any(char::is_control), "{text:?}");
    }
}

#[test]
fn html_is_shown_but_comments_are_not() {
    for (markdown, expected) in [
        ("with <tag> markers", vec!["with <tag> markers"]),
        ("before\n<div>inside</div>\nafter", vec!["before", "", "<div>inside</div>", "after"]),
        ("<!-- c --> trailing text", vec!["trailing text"]),
        ("<div>\n<!-- c -->a</div>", vec!["<div>", "a</div>"]),
        ("<div title=\"<!--\">\nhello\n</div>", vec!["<div title=\"<!--\">", "hello", "</div>"]),
        ("<script>\nx = '<!-- c -->';\n</script>", vec!["<script>", "x = '<!-- c -->';", "</script>"]),
        ("<!--\nmulti\nline\n-->\ntext", vec!["text"]),
        ("text\n\n<!-- streaming", vec!["text"]),
        ("a\n\n> <!-- c -->\n\nb", vec!["a", "", "b"]),
        ("# <!-- c --> Title", vec!["Title"]),
        ("a <!-- c -->b", vec!["a b"]),
        ("a<!-- c --> b", vec!["a b"]),
        ("a <!-- x --> <!-- y --> b", vec!["a b"]),
        ("1. a\n2. <!-- c -->\n3. b", vec!["1. a", "2. b"]),
        ("- a\n\n- <!-- c -->\n\n- b", vec!["• a", "", "• b"]),
        ("> q\n>\n> <!-- c -->\n>\n> r", vec!["│ q", "│", "│ r"]),
        ("- a\n\n  <!-- c -->\n\n  b\n- <!-- c --> item", vec!["• a", "", "  b", "", "• item"]),
    ] {
        assert_eq!(show(markdown, 60), expected, "{markdown:?}");
    }
}

#[test]
fn long_code_wraps_inside_its_border() {
    for (markdown, columns, expected) in [
        ("```\ncomposer require symfony/tui\n```", 20, vec!["  composer require", "  symfony/tui"]),
        ("```rust\nlet total = price + shipping;\n```", 20, vec!["  let total = price", "  + shipping;"]),
        ("    composer require symfony/tui", 20, vec!["  composer require", "  symfony/tui"]),
        ("```\nabcdefghijklmno\n```", 12, vec!["  abcdefghij", "  klmno"]),
        ("```\n日本語日本語\n```", 9, vec!["  日本語", "  日本語"]),
        ("```\na\n\n    b\n```", 20, vec!["  a", "", "      b"]),
    ] {
        let lines = show(markdown, columns);
        assert_eq!(lines[1..lines.len() - 1], expected);
        assert_eq!([&lines[0], &lines[lines.len() - 1]], [&"─".repeat(columns); 2]);
    }
}

#[test]
fn a_partial_closing_fence_is_not_code() {
    for (partial, complete) in [
        ("```\necho 1;\n`", "```\necho 1;\n```"),
        ("```php\necho 1;\n``", "```php\necho 1;\n```"),
        ("~~~~\nx\n~~~", "~~~~\nx\n~~~~"),
        ("- a\n\n  ```\n  x\n  ``", "- a\n\n  ```\n  x\n  ```"),
        ("> ```\n> x\n> ``", "> ```\n> x\n> ```"),
    ] {
        assert_eq!(show(partial, 20), show(complete, 20), "{partial:?}");
    }
    for (markdown, last) in [
        ("```\nx\n``\n```\n\nafter", "  ``"),
        ("```\nx\n``\n```", "  ``"),
        ("```\nx\n``\n````", "  ``"),
        ("````md\n```php\necho 1;\n```\n````", "  ```"),
        ("- a\n\n  ```\n  x\n  ``\n  ```", "    ``"),
        ("```\nx\n``\n```\n\n[a]: https://example.com", "  ``"),
        ("```\nx\n``\n", "  ``"),
    ] {
        assert!(show(markdown, 20).iter().any(|line| line == last), "{markdown:?}");
    }
}

#[test]
fn lists_keep_their_spacing() {
    let border = "  ──────────────────";
    for (markdown, expected) in [
        ("- a\n- b", vec!["• a", "• b"]),
        ("- a\n\n- b\n- c", vec!["• a", "", "• b", "", "• c"]),
        ("1. a\n\n2. b", vec!["1. a", "", "2. b"]),
        ("1. a\n\n   b\n\n   c\n2. d", vec!["1. a", "", "   b", "", "   c", "", "2. d"]),
        ("- a\n\n  ```\n  x\n  ```", vec!["• a", "", border, "    x", border]),
        ("- a\n\n  - b\n  - c", vec!["• a", "", "  • b", "  • c"]),
        ("- a\n  b", vec!["• a", "  b"]),
        ("- a\n  - b", vec!["• a", "  • b"]),
        ("1. a\n2.\n3. c", vec!["1. a", "2.", "3. c"]),
        ("-\n- b\n-", vec!["•", "• b", "•"]),
        ("- a\n\n-\n\n- c", vec!["• a", "", "•", "", "• c"]),
        ("- a\n  - b\n  -\n  - c", vec!["• a", "  • b", "  •", "  • c"]),
        ("> - a\n> -", vec!["│ • a", "│ •"]),
        ("9. a b c d e f g h i\n10. j", vec!["9. a b c d e f g h i", "10. j"]),
    ] {
        assert_eq!(show(markdown, 20), expected, "{markdown:?}");
    }
    assert_eq!(
        show("- [x] done\n- [ ] todo that wraps onto a second line\n1. [x] first\n\n   more", 24),
        ["• [x] done", "• [ ] todo that wraps", "      onto a second line", "", "1. [x] first", "", "       more",]
    );
}

#[test]
fn narrow_tables_keep_words_whole() {
    for (markdown, columns, expected) in [
        (
            "| Id | Description |\n|---|---|\n| alpha | the first letter of the greek alphabet |",
            34,
            vec![
                "┌───────┬────────────────────────┐",
                "│ Id    │ Description            │",
                "├───────┼────────────────────────┤",
                "│ alpha │ the first letter of    │",
                "│       │ the greek alphabet     │",
                "└───────┴────────────────────────┘",
            ],
        ),
        (
            "| Flag | 值 |\n|---|---|\n| ENABLE_EXPERIMENTAL_FEATURE | 否 |",
            24,
            vec![
                "┌─────────────────┬────┐",
                "│ Flag            │ 值 │",
                "├─────────────────┼────┤",
                "│ ENABLE_EXPERIME │ 否 │",
                "│ NTAL_FEATURE    │    │",
                "└─────────────────┴────┘",
            ],
        ),
        (
            "| Id | 説明 |\n|---|---|\n| alpha beta gamma | 日本語の長い説明 |",
            27,
            vec![
                "┌─────────────┬───────────┐",
                "│ Id          │ 説明      │",
                "├─────────────┼───────────┤",
                "│ alpha beta  │ 日本語の  │",
                "│ gamma       │ 長い説明  │",
                "└─────────────┴───────────┘",
            ],
        ),
        (
            "| 是 | ab | cd |\n|---|---|---|\n| 否 | ef | gh |",
            14,
            vec![
                "┌────┬───┬───┐",
                "│ 是 │ a │ c │",
                "│    │ b │ d │",
                "├────┼───┼───┤",
                "│ 否 │ e │ g │",
                "│    │ f │ h │",
                "└────┴───┴───┘",
            ],
        ),
        ("| 是 | 否 |\n|---|---|\n| 日 | 本 |", 10, vec!["是 | 否", "日 | 本"]),
    ] {
        assert_eq!(show(markdown, columns), expected);
    }
    let wide = format!("| {} | b | c |\n|---|---|---|\n| {} | y | z |", "W".repeat(60), "X".repeat(60));
    for columns in [14, 16, 20, 30] {
        assert!(lines(&wide, columns).iter().all(|line| line.width() == columns));
    }
}

const DOCUMENT: &str = "# Title\n\nSome **bold** text with `code` and https://example.com.\nMore.\n\n- one\n- two\n\n  \
    three\n\n```rust\nfn main() {\n    /* a\n b */\n}\n```\n\n| a | b |\n|---|---|\n| 1 | 日本 |\n\n> quote\ngoes on\n\n    \
    indented\n\nSetext\n===\n\n1. x\n   - y\n\n<div>\n<!-- c -->\n</div>\n\nThe end\n";

#[test]
fn added_text_gives_the_same_as_the_whole_text() {
    let (mut growing, handle) = ui("");
    let size = Size { columns: 24, rows: 24 };
    for (start, char) in DOCUMENT.char_indices() {
        growing.edit(handle, |markdown| markdown.push(char.encode_utf8(&mut [0; 4])));
        let frame = growing.frame(size, Instant::now());
        let end = start + char.len_utf8();
        let whole = lines(&DOCUMENT[..end], 24);
        assert!(frame.lines.iter().eq(whole.iter()), "{:?}", &DOCUMENT[..end]);
    }
    // Everything is read again for another width or style.
    let frame = growing.frame(Size { columns: 40, rows: 24 }, Instant::now());
    assert!(frame.lines.iter().eq(lines(DOCUMENT, 40).iter()));
    growing.add_styles(StyleSheet::new().rule("markdown::heading", Style::new().fg(Color::RED)));
    let frame = growing.frame(size, Instant::now());
    assert_eq!(frame.lines.iter().next().unwrap().spans()[0].style.fg, Some(Color::RED));
}

#[test]
fn anything_can_be_shown_at_any_width() {
    let mut nested = String::new();
    for depth in 0..200 {
        nested.push_str(&format!("{}- {depth}\n", "  ".repeat(depth)));
    }
    let quotes = ">".repeat(3000) + " deep";
    let stars = "*".repeat(500) + "a" + &"*".repeat(500);
    let links = "[".repeat(300) + "a" + &"](b)".repeat(300);
    for markdown in [DOCUMENT, &nested, &quotes, &stars, &links, "|\n|-|", "- [ ]", "[](x)", "[a]: b"] {
        for columns in [1, 2, 3, 5, 9, 30, 200] {
            show(markdown, columns);
        }
    }
}
