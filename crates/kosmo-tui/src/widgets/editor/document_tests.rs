//! Most of these are Symfony's `EditorDocumentTest` and `EditorTest`.

use super::*;

fn document(text: &str) -> Document {
    let mut document = Document::default();
    document.set_text(text);
    document
}

fn typed(text: &str) -> Document {
    let mut document = Document::default();
    document.insert(text);
    document
}

fn at(line: usize, column: usize) -> Position {
    Position { line, column }
}

fn numbered(count: usize) -> String {
    (1..=count).map(|line| format!("line {line}")).collect::<Vec<_>>().join("\n")
}

#[test]
fn setting_text_starts_over() {
    let mut document = typed("A");
    document.insert("B");
    document.undo();
    document.set_text("a\r\nb\rc");
    assert_eq!(document.text(), "a\nb\nc");
    assert_eq!(document.cursor(), at(0, 0));
    assert!(!document.undo() && !document.redo());
}

#[test]
fn inserts_lines_at_the_cursor() {
    let mut document = typed("HelloWorld");
    document.move_to(at(0, 5));
    document.new_line();
    assert_eq!(document.text(), "Hello\nWorld");
    assert_eq!(document.cursor(), at(1, 0));
    document.insert("a\nb\nc");
    assert_eq!(document.text(), "Hello\na\nb\ncWorld");
    assert_eq!(document.cursor(), at(3, 1));
}

#[test]
fn deletes_characters_and_joins_lines() {
    let mut document = document("Hello\nWorld");
    assert!(!document.delete_left());
    assert!(document.delete_right());
    document.move_line_end();
    assert!(document.delete_right());
    assert_eq!(document.text(), "elloWorld");
    assert_eq!(document.cursor(), at(0, 4));
    assert!(document.delete_left());
    assert_eq!(document.text(), "ellWorld");
    document.move_line_end();
    assert!(!document.delete_right());
}

#[test]
fn deletes_whole_characters() {
    for (text, expected) in [
        ("café", "caf"),
        ("hello👋", "hello"),
        ("日本", "日"),
        ("a👨‍👩‍👧‍👦", "a"),
        ("e\u{301}", ""),
    ] {
        let mut document = document(text);
        document.move_line_end();
        document.delete_left();
        assert_eq!(document.text(), expected);
    }
}

#[test]
fn deletes_lines() {
    let mut document = document("abcde\n日本\nlast");
    document.move_to(at(0, 4));
    assert!(document.delete_line());
    assert_eq!(document.cursor(), at(0, 3), "between the two characters, not inside the second");
    document.delete_line();
    document.delete_line();
    assert!(document.is_empty());
    assert!(!document.delete_line());
}

#[test]
fn deletes_words_and_parts_of_lines() {
    let mut document = document("hello world");
    assert!(document.delete_word_right());
    assert_eq!(document.text(), " world");
    document.move_line_end();
    assert!(document.delete_word_left());
    assert_eq!(document.text(), " ");
    document.set_text("hello world");
    document.move_to(at(0, 5));
    assert!(document.delete_to_line_end());
    assert!(!document.delete_to_line_end());
    assert!(document.delete_to_line_start());
    assert!(!document.delete_to_line_start());
}

#[test]
fn moves_across_lines() {
    let mut document = document("AB\nCD");
    assert!(!document.move_left());
    document.move_line_end();
    assert!(document.move_right());
    assert_eq!(document.cursor(), at(1, 0));
    assert!(document.move_left());
    assert_eq!(document.cursor(), at(0, 2));
    assert!(document.move_word_right());
    assert_eq!(document.cursor(), at(1, 0));
    assert!(document.move_word_left());
    assert_eq!(document.cursor(), at(0, 2));
    document.move_to_end();
    assert!(!document.move_right() && !document.move_word_right() && !document.move_line_end());
}

#[test]
fn moves_by_rows() {
    type Moves<'a> = &'a [(isize, usize, usize)];
    let cases: [(&str, &str, Position, usize, Moves); 8] = [
        (
            "up from the end of a wrapped line",
            "x\naaa bbb ccc",
            at(1, 11),
            5,
            &[(-1, 1, 7), (-1, 1, 3), (-1, 0, 1), (-1, 0, 1)],
        ),
        (
            "down through a wrapped line",
            "xy\naaa bbb ccc\nz",
            at(0, 1),
            5,
            &[(1, 1, 1), (1, 1, 5), (1, 1, 9), (1, 2, 1), (1, 2, 1)],
        ),
        ("the end of a row belongs to the next one", "aaaaa\nbbbbbccc", at(0, 5), 5, &[(1, 1, 4), (1, 1, 8)]),
        ("several rows", "aaa bbb ccc\naaa bbb ccc", at(0, 0), 5, &[(4, 1, 4), (-3, 0, 4), (9, 1, 8), (-9, 0, 0)]),
        ("wide characters", "中文字\n0123456789", at(0, 9), 20, &[(1, 1, 6), (-1, 0, 9)]),
        ("accented letters", "éééé\n0123456789", at(0, 8), 20, &[(1, 1, 4), (-1, 0, 8)]),
        ("wrapped wide characters", "中文字中文字", at(0, 3), 6, &[(1, 0, 12), (-1, 0, 3)]),
        ("empty line", "ab\n\nab", at(0, 2), 20, &[(1, 1, 0), (1, 2, 0)]),
    ];
    for (name, text, start, columns, moves) in cases {
        let mut document = document(text);
        document.move_to(start);
        for (rows, line, column) in moves {
            let moved = document.cursor() != at(*line, *column);
            assert_eq!(document.move_rows(*rows, columns), moved, "{name}");
            assert_eq!(document.cursor(), at(*line, *column), "{name}");
        }
    }
}

#[test]
fn moves_over_a_wrapped_paste() {
    for (before, from_end, rows, expected) in [("", false, 1, 4), ("", true, -1, 0), ("ab ", false, 1, 7)] {
        let mut document = typed(before);
        document.paste(&numbered(12));
        if !from_end {
            document.move_line_start();
        }
        assert!(document.move_rows(rows, 10));
        assert_eq!(document.cursor(), at(0, expected));
        assert!(!document.move_rows(rows, 10));
    }
}

#[test]
fn jumps_to_characters() {
    for (text, char, expected) in [
        ("Hello World", 'W', Some(at(0, 6))),
        ("aabaa", 'a', Some(at(0, 1))),
        ("Hello\nWorld", 'W', Some(at(1, 0))),
        ("Hello", 'Z', None),
    ] {
        let mut document = document(text);
        assert_eq!(document.jump(char, true), expected.is_some());
        assert_eq!(document.cursor(), expected.unwrap_or_default());
    }
    let mut document = document("Hello\nWorld");
    document.move_to_end();
    assert!(document.jump('o', false));
    assert_eq!(document.cursor(), at(1, 1));
    assert!(document.jump('o', false));
    assert_eq!(document.cursor(), at(0, 4));
    assert!(!document.jump('o', false));
}

#[test]
fn undoes_and_redoes() {
    let mut document = Document::default();
    assert!(!document.undo());
    for text in ["A", "B", "C"] {
        document.insert(text);
    }
    assert!(document.undo() && document.undo());
    assert_eq!(document.text(), "A");
    assert!(document.redo() && document.redo());
    assert_eq!(document.text(), "ABC");
    assert!(!document.redo());
    document.undo();
    document.insert("D");
    assert_eq!(document.text(), "ABD");
    assert!(!document.redo());
}

#[test]
fn undoes_typing_by_word() {
    let mut document = Document::default();
    for char in "one two".chars() {
        document.type_text(char.encode_utf8(&mut [0; 4]));
    }
    document.undo();
    assert_eq!(document.text(), "one");
    document.undo();
    assert_eq!(document.text(), "");
}

#[test]
fn undo_takes_a_limited_amount_of_memory() {
    let mut document = document(&"x".repeat(5 * 1024 * 1024));
    for _ in 0..20 {
        document.insert("y");
    }
    assert!((1..10).contains(&document.undo.len()));
    assert!(document.undo());
    for _ in 0..200 {
        document.set_text("");
        document.insert("y");
    }
    assert!(document.undo.len() <= UNDO_STEPS);
}

#[test]
fn yanks_what_was_cut() {
    let mut document = typed("Hello World");
    assert!(!document.yank() && !document.yank_pop());
    document.delete_to_line_start();
    assert!(document.yank());
    assert_eq!(document.text(), "Hello World");

    // Cutting twice in a row gives one piece.
    document.delete_word_left();
    document.delete_word_left();
    document.set_text("");
    document.yank();
    assert_eq!(document.text(), "Hello World");
}

#[test]
fn yank_pop_goes_through_earlier_cuts() {
    let mut document = typed("first line\none two");
    document.delete_word_left();
    document.move_line_start();
    document.delete_to_line_end();
    document.insert("x");
    document.delete_to_line_start();
    document.yank();
    assert_eq!(document.text(), "first line\nx");
    assert!(document.yank_pop());
    assert_eq!(document.text(), "first line\none ");
    assert!(document.yank_pop());
    assert_eq!(document.text(), "first line\ntwo");

    document.set_text("abcdef");
    assert!(!document.yank_pop());
    assert_eq!(document.text(), "abcdef");
}

#[test]
fn moving_ends_a_cut() {
    type Step = fn(&mut Document) -> bool;
    let cases: [(Step, Step, &str); 8] = [
        (Document::move_left, Document::delete_to_line_start, "ccc"),
        (Document::move_right, Document::delete_to_line_end, "ee"),
        (Document::move_line_start, Document::delete_to_line_end, "ccc eee"),
        (Document::move_line_end, Document::delete_to_line_start, "ccc eee"),
        (|document| document.move_rows(-1, 80), Document::delete_to_line_end, "bbb"),
        (|document| document.move_rows(1, 80), Document::delete_to_line_end, "ggg"),
        (Document::move_word_left, Document::delete_to_line_end, "ccc eee"),
        (Document::move_word_right, Document::delete_to_line_start, "ccc eee"),
    ];
    for (go, kill, expected) in cases {
        let mut document = document("aaa bbb\nccc ddd eee\nfff ggg");
        document.move_to(at(1, 8));
        document.delete_word_left();
        go(&mut document);
        kill(&mut document);
        assert_eq!(document.kills.back().unwrap(), expected);
    }
}

#[test]
fn small_pastes_are_ordinary_text() {
    let mut document = typed("ab");
    document.move_to(at(0, 1));
    document.paste("X\nY");
    assert_eq!(document.text(), "aX\nYb");
    assert_eq!(document.cursor(), at(1, 1));
    assert!(document.undo());
    assert_eq!(document.text(), "ab");
}

#[test]
fn pastes_cannot_reach_the_terminal() {
    let mut document = Document::default();
    document.paste("hello\x1b]0;evil\x07\x1b[31mred\x1b[0m\tworld\x7f\nline2\u{9b}31m\u{10f000}");
    assert_eq!(document.text(), "hello]0;evil[31mred[0m\tworld\nline231m");
}

#[test]
fn long_pastes_are_one_character() {
    let mut document = typed("see ");
    document.paste(&numbered(12));
    document.insert(" please");
    let shown = |document: &Document| document.shown(0).text.into_owned();
    assert_eq!(shown(&document), "see [paste #1 +12 lines] please");
    assert_eq!(document.text(), format!("see {} please", numbered(12)));

    // Left over the word and to the end of the paste, then over the paste.
    document.move_word_left();
    document.move_word_left();
    assert_eq!(document.cursor(), at(0, 4));
    document.move_word_right();
    assert_eq!(document.cursor(), at(0, 8));
    document.delete_left();
    assert_eq!(shown(&document), "see  please");
    document.undo();
    assert_eq!(shown(&document), "see [paste #1 +12 lines] please");

    document.paste(&"x".repeat(5000));
    assert_eq!(shown(&document), "see [paste #1 +12 lines][paste #2 5000 characters] please");
    document.set_text("[paste #1 +12 lines]");
    assert_eq!(document.text(), "[paste #1 +12 lines]");
}

#[test]
fn a_cut_paste_comes_back_in_full() {
    let mut document = typed("keep a ");
    document.paste(&numbered(12));
    document.insert(" b");
    document.move_to(at(0, 5));
    document.delete_to_line_end();
    document.set_text("");
    document.yank();
    assert_eq!(document.text(), format!("a {} b", numbered(12)));
}

#[test]
fn lands_between_characters() {
    let mut document = document("日本語");
    for (asked, expected) in [(0, 0), (1, 0), (2, 0), (3, 3), (4, 3), (6, 6), (99, 9)] {
        document.move_to(at(0, asked));
        assert_eq!(document.cursor().column, expected);
    }
    document.set_text("abcde\n日本");
    document.move_to(at(0, 3));
    document.move_rows(1, 80);
    document.insert("x");
    assert_eq!(document.text(), "abcde\n日x本");
}

#[test]
fn rows_cover_the_whole_text() {
    let document = document("aaa bbb\n\nc");
    let rows: Vec<_> = document.rows(5).into_iter().map(|row| (row.line, row.range, row.last)).collect();
    assert_eq!(rows, [(0, 0..4, false), (0, 4..7, true), (1, 0..0, true), (2, 0..1, true)]);
}
