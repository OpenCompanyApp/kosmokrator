//! The wrapping cases come from Symfony's `TextWrapperTest` and `AnsiUtilsTest`.

use super::*;

fn wrap(text: &str, columns: usize) -> Vec<String> {
    split_lines(text).flat_map(|line| Line::plain(line).wrap(columns)).map(|line| line.text()).collect()
}

fn wrap_ansi(text: &str, columns: usize) -> Vec<String> {
    Line::from_ansi(text).into_iter().flat_map(|line| line.wrap(columns)).map(|line| line.to_ansi()).collect()
}

fn chunks(text: &str, columns: usize) -> Vec<&str> {
    wrap_chunks(text, columns).into_iter().map(|range| &text[range]).collect()
}

#[test]
fn wraps_at_words() {
    for (text, columns, expected) in [
        ("Hello", 20, &["Hello"][..]),
        ("", 20, &[""]),
        ("Hello World", 5, &["Hello", "World"]),
        ("Hello\nWorld", 20, &["Hello", "World"]),
        ("Hello\r\nWorld", 20, &["Hello", "World"]),
        ("Hello\rWorld\r", 20, &["Hello", "World", ""]),
        ("a\r\nb\rc\nd", 20, &["a", "b", "c", "d"]),
        ("Hello\r\nWorld", 0, &["Hello", "World"]),
        ("Hello   World", 20, &["Hello   World"]),
        ("Hello\tWorld", 10, &["Hello", "World"]),
        ("ab\tcd", 5, &["ab", "cd"]),
        ("Hello\t\tWorld", 10, &["Hello", "World"]),
        ("abcdefghij", 4, &["abcd", "efgh", "ij"]),
        ("ab abcdefghij k", 4, &["ab", "abcd", "efgh", "ij k"]),
    ] {
        assert_eq!(wrap(text, columns), expected, "{text:?} at {columns}");
    }
}

#[test]
fn breaks_between_cjk_characters() {
    for (text, columns, expected) in [
        ("This is 中文汉字测试", 12, &["This is 中文", "汉字测试"][..]),
        ("中文汉字ab", 9, &["中文汉字", "ab"]),
        ("ひらがなカタカナ", 10, &["ひらがなカ", "タカナ"]),
        ("中文、汉字。测试", 8, &["中文、汉", "字。测试"]),
    ] {
        assert_eq!(wrap(text, columns), expected);
        let trimmed: Vec<&str> = chunks(text, columns).into_iter().map(str::trim_end).collect();
        assert_eq!(trimmed, expected);
    }
}

#[test]
fn keeps_emoji_sequences_together() {
    let thumbs = "\u{1F44D}\u{1F3FD}";
    assert_eq!(wrap(&thumbs.repeat(3), 4), [thumbs.repeat(2), thumbs.to_owned()]);
    assert_eq!(width(thumbs), 2);
    assert_eq!(width("👨‍👩‍👧‍👦"), 2);
    assert_eq!(width("❤\u{fe0f}"), 2);
    assert_eq!(width("e\u{301}"), 1);
    assert_eq!(width("🇧🇪"), 2);
    assert_eq!(width("a\tb"), 5);
}

#[test]
fn styles_continue_on_wrapped_lines_and_cover_only_their_text() {
    assert_eq!(wrap_ansi("\x1b[1mHello World\x1b[0m", 6), ["\x1b[0;1mHello\x1b[0m", "\x1b[0;1mWorld\x1b[0m"]);
    assert_eq!(wrap_ansi("\x1b[44m中\x1b[49m文", 2), ["\x1b[0;44m中\x1b[0m", "文"]);
    assert_eq!(wrap_ansi("abc\x1b[44mdef\x1b[49m", 3), ["abc", "\x1b[0;44mdef\x1b[0m"]);
    assert_eq!(wrap_ansi("ab \x1b[4mcd\x1b[24m ef", 5), ["ab \x1b[0;4mcd\x1b[0m", "ef"]);
    assert_eq!(wrap_ansi("\x1b[4mab cd\nef gh\x1b[24m", 2).len(), 4);
    let link = wrap_ansi("see \x1b]8;;https://x.org\x07the link text\x1b]8;;\x07 end", 10);
    assert_eq!(
        link,
        [
            "see \x1b]8;;https://x.org\x1b\\\x1b[0mthe\x1b]8;;\x1b\\\x1b[0m",
            "\x1b]8;;https://x.org\x1b\\\x1b[0mlink text\x1b]8;;\x1b\\\x1b[0m",
            "end"
        ]
    );
}

#[test]
fn chunks_cover_the_whole_text() {
    assert_eq!(chunks("", 20), [""]);
    assert_eq!(chunks("hello world", 6), ["hello ", "world"]);
    assert_eq!(chunks("aa bb cc dd", 3), ["aa ", "bb ", "cc ", "dd"]);
    assert_eq!(chunks("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    assert_eq!(chunks("abc   def", 4).last(), Some(&"def"));
    assert_eq!(chunks("café world", 6), ["café ", "world"]);
    assert_eq!(chunks(" aＡ", 2), [" ", "a", "Ａ"]);
    assert_eq!(chunks("abcd efgＡ", 4), ["abcd", " ", "efg", "Ａ"]);
    assert_eq!(chunks("a bcＡ", 4), ["a ", "bcＡ"]);
    assert_eq!(chunks(" Ａ", 1), [" ", "Ａ"]);
    assert_eq!(chunks("Hello\tWorld", 9), ["Hello\t", "World"]);
    let text = "This is a longer text that should be wrapped properly across multiple lines";
    assert_eq!(chunks(text, 15).concat(), text);
}

#[test]
fn truncates_and_slices_by_column() {
    let cut = |text: &str, columns, ellipsis: &str| Line::plain(text).truncate(columns, ellipsis).text();
    assert_eq!(cut("Hello World", 8, "..."), "Hello...");
    assert_eq!(cut("Hello", 8, "..."), "Hello");
    assert_eq!(cut("Hello", 2, "..."), "..");
    assert_eq!(cut("Hello", 0, "..."), "");
    assert_eq!(cut("日本語", 5, "…"), "日本…");
    assert_eq!(cut("日本語", 4, "…"), "日…");

    let slice = |range| Line::plain("a日b").slice(range).text();
    assert_eq!(slice(0..2), "a ");
    assert_eq!(slice(2..4), " b");
    assert_eq!(slice(1..3), "日");
    assert_eq!(slice(0..9), "a日b");
    assert_eq!(Line::plain("e\u{301}x").slice(1..2).text(), "x");
}

#[test]
fn a_filled_style_only_fills_what_is_open() {
    let outer = TextStyle::new().fg(Color::RED).bg(Color::BLUE).bold();
    let mut inner = TextStyle::new().fg(Color::GREEN);
    inner.set(Attr::Bold, Some(false));
    let merged = inner.inside(&outer);
    assert_eq!((merged.fg, merged.bg), (Some(Color::GREEN), Some(Color::BLUE)));
    assert!(!merged.is(Attr::Bold));
    assert!(TextStyle::new().inside(&outer).is(Attr::Bold));
}

#[test]
fn nothing_can_send_a_command_to_the_terminal() {
    let hostile = "a\x1b]52;c;ZXZpbA==\x07b\x1b[2Jc\u{9b}2Jd\x08\u{202e}e\u{7f}";
    for line in [Line::plain(hostile), Line::from_ansi(hostile).remove(0)] {
        let sent = line.to_ansi();
        assert!(!sent.chars().any(|char| char.is_control() || char == '\u{202e}'), "{sent:?}");
    }
    assert_eq!(Line::from_ansi("a\x1b]52;c;x\x07b").remove(0).text(), "ab");
    let link = Line::from_ansi("\x1b]8;;https://x.org/\u{e9}\x07text").remove(0);
    assert_eq!(link.spans()[0].style.link, None);
    assert_eq!(TextStyle::new().link("https://x.org/\x1b\\\x1b[2J").link, None);
}

#[test]
fn a_carriage_return_starts_the_line_over() {
    let lines: Vec<String> = Line::from_ansi("10%\r50%\r100%\r\ndone\n").into_iter().map(|line| line.text()).collect();
    assert_eq!(lines, ["100%", "done"]);
}

#[test]
fn equal_neighbours_become_one_span() {
    let line = Line::from([Span::plain("a"), Span::plain("b"), Span::new("c", TextStyle::new().bold())]);
    assert_eq!(line.spans().len(), 2);
    assert_eq!((line.width(), line.text().as_str()), (3, "abc"));
}
