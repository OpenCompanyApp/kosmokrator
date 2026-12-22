//! What a terminal shows after any series of frames.

use kosmo_tui::{
    Color, ColorDepth, Cursor, CursorShape, Frame, Line, Lines, Mode, Screen, Size, Terminal, TextStyle,
    VirtualTerminal,
};

fn frame(lines: &[&str]) -> Frame {
    Frame { lines: lines.iter().map(|line| Line::plain(*line)).collect::<Vec<_>>().into(), cursor: None }
}

fn numbered(range: std::ops::Range<usize>) -> Frame {
    let lines: Vec<Line> = range.map(|index| Line::plain(format!("line {index}"))).collect();
    Frame { lines: lines.into(), cursor: None }
}

struct Setup {
    screen: Screen,
    terminal: VirtualTerminal,
}

impl Setup {
    fn new(mode: Mode, columns: usize, rows: usize) -> Self {
        Self { screen: Screen::new(mode, ColorDepth::True), terminal: VirtualTerminal::new(columns, rows) }
    }

    /// Draws and returns what was sent for it.
    fn draw(&mut self, frame: &Frame) -> String {
        self.terminal.written.clear();
        self.screen.draw(frame, &mut self.terminal).unwrap();
        self.terminal.written.clone()
    }
}

#[test]
fn starts_below_the_prompt() {
    let mut setup = Setup::new(Mode::Inline, 20, 5);
    setup.terminal.write("$ kosmo\r\n").unwrap();
    setup.draw(&frame(&["one", "two"]));
    assert_eq!(setup.terminal.text(), ["$ kosmo", "one", "two", "", ""]);
    setup.draw(&frame(&["one", "2", "three", "four", "five"]));
    assert_eq!(setup.terminal.text(), ["one", "2", "three", "four", "five"]);
    assert_eq!(setup.terminal.scrollback(), ["$ kosmo"]);
}

#[test]
fn sends_only_the_lines_that_changed() {
    let mut setup = Setup::new(Mode::Inline, 20, 10);
    setup.draw(&frame(&["one", "two", "three"]));
    let sent = setup.draw(&frame(&["one", "TWO", "three"]));
    assert!(sent.contains("TWO") && !sent.contains("one") && !sent.contains("three"), "{sent:?}");
    assert_eq!(setup.draw(&frame(&["one", "TWO", "three"])), "");
    assert!(sent.starts_with("\x1b[?2026h") && sent.ends_with("\x1b[?2026l"));
}

#[test]
fn everything_that_scrolls_off_stays_in_the_scrollback() {
    let mut setup = Setup::new(Mode::Inline, 20, 4);
    for count in 1..30 {
        let sent = setup.draw(&numbered(0..count));
        assert!(!sent.contains("\x1b[2J"));
    }
    let expected: Vec<String> = (0..29).map(|index| format!("line {index}")).collect();
    assert_eq!(setup.terminal.scrollback(), expected[..25]);
    assert_eq!(setup.terminal.text(), expected[25..]);
}

#[test]
fn a_change_above_the_window_writes_everything_again() {
    let mut setup = Setup::new(Mode::Inline, 20, 3);
    setup.draw(&frame(&["a", "b", "c", "d", "e"]));
    setup.draw(&frame(&["a", "B", "c", "d", "e"]));
    assert_eq!((setup.terminal.scrollback().join(""), setup.terminal.text().join("")), ("aB".into(), "cde".into()));
}

#[test]
fn shrinking_redraws_only_the_window() {
    let mut setup = Setup::new(Mode::Inline, 20, 4);
    setup.draw(&numbered(0..10));
    let sent = setup.draw(&numbered(0..8));
    assert!(!sent.contains("\x1b[3J"));
    assert_eq!(setup.terminal.text(), ["line 4", "line 5", "line 6", "line 7"]);
    setup.draw(&numbered(0..12));
    assert_eq!(setup.terminal.text(), ["line 8", "line 9", "line 10", "line 11"]);
}

#[test]
fn a_new_size_starts_on_an_empty_screen() {
    let mut setup = Setup::new(Mode::Inline, 20, 4);
    setup.draw(&numbered(0..6));
    setup.terminal.resize(10, 5);
    setup.draw(&numbered(0..6));
    assert_eq!(setup.terminal.text(), ["line 1", "line 2", "line 3", "line 4", "line 5"]);
    assert_eq!(setup.terminal.scrollback(), ["line 0"]);
}

#[test]
fn styles_do_not_leak_into_other_lines() {
    let mut setup = Setup::new(Mode::Inline, 6, 3);
    let red = Line::styled("red", TextStyle::new().bg(Color::RED).link("https://x.org"));
    let lines: Lines = vec![red.clone(), Line::plain("plain")].into();
    setup.draw(&Frame { lines, cursor: None });
    let screen = setup.terminal.screen();
    assert_eq!(screen[0].spans()[0], red.spans()[0]);
    assert!(screen[0].spans()[1].style.is_plain() && screen[1].spans()[0].style.is_plain());
}

#[test]
fn shows_the_cursor_where_the_frame_says() {
    for mode in [Mode::Inline, Mode::Fullscreen] {
        let mut setup = Setup::new(mode, 20, 4);
        let mut frame = numbered(0..3);
        setup.draw(&frame);
        assert_eq!(setup.terminal.cursor(), None);
        frame.cursor = Some(Cursor { row: 1, column: 5, shape: CursorShape::Bar });
        let sent = setup.draw(&frame);
        assert!(!sent.contains("line"));
        assert_eq!((setup.terminal.cursor(), setup.terminal.cursor_shape()), (Some((1, 5)), CursorShape::Bar));
        let mut long = numbered(0..10);
        long.cursor = Some(Cursor { row: 9, column: 20, shape: CursorShape::Block });
        setup.draw(&long);
        assert_eq!(setup.terminal.cursor(), Some((3, 19)));
        long.cursor = Some(Cursor { row: 2, column: 0, shape: CursorShape::Block });
        setup.draw(&long);
        assert_eq!(setup.terminal.cursor(), None, "the cursor's line has scrolled off");
    }
}

#[test]
fn finishing_leaves_room_for_the_shell() {
    let mut setup = Setup::new(Mode::Inline, 20, 4);
    let mut frame = frame(&["one", "two", "three"]);
    frame.cursor = Some(Cursor { row: 0, column: 1, shape: CursorShape::Bar });
    setup.draw(&frame);
    setup.screen.finish(&mut setup.terminal).unwrap();
    setup.terminal.write("$ ").unwrap();
    assert_eq!(setup.terminal.text(), ["one", "two", "three", "$"]);
    assert_eq!(setup.terminal.cursor(), Some((3, 2)));
    setup.draw(&frame);
    assert_eq!(setup.terminal.text(), ["three", "one", "two", "three"]);
}

#[test]
fn fullscreen_writes_single_rows() {
    let mut setup = Setup::new(Mode::Fullscreen, 20, 3);
    setup.draw(&frame(&["one", "two", "three"]));
    let sent = setup.draw(&frame(&["one", "2"]));
    assert!(!sent.contains("one"));
    assert_eq!(setup.terminal.text(), ["one", "2", ""]);
    assert!(setup.terminal.scrollback().is_empty());
}

/// Thousands of random changes, each compared with what the terminal must show.
#[test]
fn any_series_of_frames_ends_up_on_the_screen() {
    let mut seed = 42u64;
    let mut random = move |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % below
    };
    for round in 0..300 {
        let mode = if round % 4 == 0 { Mode::Fullscreen } else { Mode::Inline };
        let mut setup = Setup::new(mode, 12, 2 + random(8));
        let mut lines: Vec<String> = Vec::new();
        for step in 0..40 {
            match random(10) {
                0..=3 => lines.extend((0..=random(4)).map(|index| format!("{step}.{index}"))),
                4 | 5 if !lines.is_empty() => {
                    let index = lines.len() - 1 - random(lines.len().min(12));
                    lines[index] = format!("~{step}");
                }
                6 => lines.truncate(lines.len() - random(lines.len() + 1).min(5)),
                7 if !lines.is_empty() => {
                    lines.remove(random(lines.len()));
                }
                8 => lines.insert(random(lines.len() + 1), "日本語日本語".into()),
                9 if random(4) == 0 => setup.terminal.resize(12 + random(9), 2 + random(8)),
                _ => {}
            }
            let Size { rows, .. } = setup.terminal.size();
            let row = lines.len().saturating_sub(1 + random(2));
            let cursor = (!lines.is_empty()).then_some(Cursor { row, column: random(12), shape: CursorShape::Block });
            let frame =
                Frame { lines: lines.iter().map(|l| Line::plain(l.as_str())).collect::<Vec<_>>().into(), cursor };
            setup.draw(&frame);
            let text = setup.terminal.text();
            let context = format!("round {round}, step {step}, {mode:?}\nexpected {lines:?}\ngot {text:?}");
            let mut expected = lines[lines.len().saturating_sub(rows)..].to_vec();
            expected.resize(rows, String::new());
            assert_eq!(text, expected, "{context}");
            if let Some(cursor) = cursor {
                let shown = cursor.row - lines.len().saturating_sub(rows);
                assert_eq!(setup.terminal.cursor(), Some((shown, cursor.column)), "{context}");
            }
        }
    }
}

#[test]
fn a_terminal_takes_pieces_that_end_anywhere() {
    let text = "a\x1b[1;31mé\x1b]0;title\x07☉\x1b[0mz\r\nüb";
    let mut whole = VirtualTerminal::new(10, 3);
    whole.feed(text.as_bytes());
    assert_eq!(whole.text()[..2].iter().map(|line| line.trim_end()).collect::<Vec<_>>(), ["aé☉z", "üb"]);
    let mut pieces = VirtualTerminal::new(10, 3);
    text.as_bytes().chunks(1).for_each(|byte| pieces.feed(byte));
    assert_eq!(whole.screen(), pieces.screen());
}
