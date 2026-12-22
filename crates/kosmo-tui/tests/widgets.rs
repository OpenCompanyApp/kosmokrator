//! Widgets driven by keys, as a terminal sends them. Many of the editor's cases are Symfony's.

use std::time::{Duration, Instant};

use kosmo_tui::widgets::{Choice, Editor, Input, Loader, Progress, Select};
use kosmo_tui::{
    Cursor, Event, Frame, Handle, InputParser, Mouse, MouseButton, MouseKind, Size, StyleSheet, Ui, Widget,
};

/// A widget alone on a screen.
struct Stage<W> {
    ui: Ui<String>,
    widget: Handle<W>,
    parser: InputParser,
    size: Size,
    now: Instant,
}

impl<W: Widget<String>> Stage<W> {
    fn new(widget: W, columns: usize, rows: usize) -> Self {
        let mut ui = Ui::new(StyleSheet::defaults());
        let widget = ui.add(ui.root(), widget);
        ui.focus(widget);
        let mut stage =
            Self { ui, widget, parser: InputParser::new(false), size: Size { columns, rows }, now: Instant::now() };
        stage.frame();
        stage
    }

    fn frame(&mut self) -> Frame {
        self.ui.frame(self.size, self.now)
    }

    fn show(&mut self) -> Vec<String> {
        self.frame().lines.iter().map(|line| line.text().trim_end().to_owned()).collect()
    }

    fn cursor(&mut self) -> (usize, usize) {
        let Cursor { row, column, .. } = self.frame().cursor.expect("a cursor");
        (row, column)
    }

    fn keys(&mut self, keys: &str) -> Vec<bool> {
        let mut events = self.parser.feed(keys.as_bytes(), self.now);
        events.extend(self.parser.tick(self.now + Duration::from_secs(1)));
        let handle = |event: Event| {
            let handled = self.ui.handle(&event, self.now);
            self.ui.frame(self.size, self.now);
            handled
        };
        events.into_iter().map(handle).collect()
    }

    fn get(&self) -> &W {
        self.ui.get(self.widget).unwrap()
    }

    fn edit<R>(&mut self, edit: impl FnOnce(&mut W) -> R) -> R {
        self.ui.edit(self.widget, edit).unwrap()
    }
}

const UP: &str = "\x1b[A";
const DOWN: &str = "\x1b[B";
const LEFT: &str = "\x1b[D";
const HOME: &str = "\x1b[H";
const PAGE_UP: &str = "\x1b[5~";
const PAGE_DOWN: &str = "\x1b[6~";

fn editor() -> Editor<String> {
    Editor::new().on_submit(|text| text)
}

fn editor_with(text: &str, editor: Editor<String>, columns: usize, rows: usize) -> Stage<Editor<String>> {
    let mut stage = Stage::new(editor, columns, rows);
    stage.edit(|editor| {
        editor.set_text(text);
        editor.move_to(Default::default());
    });
    stage.frame();
    stage
}

fn numbered(count: usize) -> String {
    (0..count).map(|line| format!("Line {line}")).collect::<Vec<_>>().join("\n")
}

#[test]
fn typed_keys_become_text() {
    let mut stage = Stage::new(editor(), 40, 24);
    stage.keys("Hello wörld 👋");
    assert_eq!(stage.show()[1], "Hello wörld 👋");
    assert_eq!(stage.cursor(), (1, 14));
    stage.keys("\x7f\x7f\x1b\rnext\nlast");
    assert_eq!(stage.get().text(), "Hello wörld\nnext\nlast");
    stage.keys("\r");
    assert_eq!(stage.ui.take_messages(), ["Hello wörld\nnext\nlast"]);
}

#[test]
fn keys_do_what_they_do_in_symfony() {
    for (text, keys, expected) in [
        ("Hello World", "\x05\x17", "Hello "),
        ("Hello World", "\x05\x1b\x7f", "Hello "),
        ("Hello World", "\x05\x01\x0b", ""),
        ("Hello World", "\x1b[1;5C\x0b", "Hello"),
        ("Hello World", "\x1bf\x15", " World"),
        ("Hello World", "\x05\x1bbX", "Hello XWorld"),
        ("Hello World", "\x04", "ello World"),
        ("Hello World", "\x1b[3~", "ello World"),
        ("Hello World", "\x1bd", " World"),
        ("a\nb\nc", "\x1b[B\x1b[107;6u", "a\nc"),
        ("Hello World", "\x1d\x57X", "Hello XWorld"),
        ("Hello World", "\x05\x1b\x1doX", "Hello WXorld"),
        ("Hello World", "\x1d\x1dW", "WHello World"),
        ("one two", "\x05\x17\x01\x19", "twoone "),
        ("one", "\x05a\x1f", "one"),
        ("one", "\x05a\x1f\x1b[122;6u", "onea"),
        ("日本", "\x05\x1b[Dx", "日x本"),
    ] {
        let mut stage = editor_with(text, editor(), 40, 24);
        stage.keys(keys);
        assert_eq!(stage.get().text(), expected, "{text:?} {keys:?}");
    }
}

#[test]
fn an_editor_is_framed_and_has_a_height() {
    let mut stage = Stage::new(editor().min_rows(4).placeholder("Ask anything"), 20, 24);
    let line = "─".repeat(20);
    assert_eq!(stage.show(), [&line, "Ask anything", "", "", "", &line]);
    assert_eq!(stage.cursor(), (1, 0));
    stage.edit(|editor| editor.set_text(&"x".repeat(30)));
    assert_eq!(stage.show().len(), 6);

    let mut stage = Stage::new(editor().frameless().min_rows(1), 20, 24);
    stage.keys("hi");
    assert_eq!(stage.show(), ["hi"]);
}

#[test]
fn long_lines_wrap_and_the_cursor_goes_along() {
    let mut stage = editor_with("x\naaa bbb ccc", editor(), 5, 24);
    assert_eq!(stage.show()[1..5], ["x", "aaa", "bbb", "ccc"]);
    stage.keys(&format!("{DOWN}{DOWN}1"));
    assert_eq!(stage.get().text(), "x\naaa 1bbb ccc");
    stage.keys(&format!("{DOWN}{DOWN}2"));
    assert_eq!(stage.get().text(), "x\naaa 1bbb ccc2");
    stage.keys(&format!("{UP}{UP}{UP}{UP}3"));
    assert_eq!(stage.get().text(), "3x\naaa 1bbb ccc2");
}

#[test]
fn keys_that_come_in_one_go_know_the_width() {
    let mut stage = editor_with("aaa bbb ccc", editor(), 5, 24);
    let events = stage.parser.feed(format!("1{DOWN}2").as_bytes(), stage.now);
    events.iter().for_each(|event| assert!(stage.ui.handle(event, stage.now)));
    assert_eq!(stage.get().text(), "1aaa b2bb ccc");
}

#[test]
fn the_cursor_stays_inside_a_full_row() {
    let mut stage = Stage::new(editor(), 5, 24);
    stage.keys("aaaaa");
    assert_eq!(stage.cursor(), (1, 4));
    stage.keys("b");
    assert_eq!(stage.cursor(), (2, 1));
    stage.edit(|editor| editor.set_text("a中文"));
    assert_eq!(stage.cursor(), (1, 3));
}

#[test]
fn long_texts_scroll() {
    let mut stage = editor_with(&numbered(20), editor().max_rows(3), 20, 24);
    assert_eq!(stage.show(), [&"─".repeat(20), "Line 0", "Line 1", "Line 2", "─── ↓ 17 more ──────"]);
    stage.keys(PAGE_DOWN);
    assert_eq!(stage.show(), ["─── ↑ 1 more ───────", "Line 1", "Line 2", "Line 3", "─── ↓ 16 more ──────"]);
    stage.keys("X");
    assert_eq!(stage.get().text().lines().nth(3), Some("XLine 3"));
    stage.keys(PAGE_UP);
    assert_eq!(stage.show()[1], "Line 0");
    stage.edit(|editor| editor.set_text("short"));
    assert_eq!(stage.show().len(), 3);
}

#[test]
fn a_filling_editor_uses_all_rows() {
    let mut stage = editor_with(&numbered(100), editor().fill(), 80, 40);
    stage.keys(&format!("{PAGE_DOWN}{HOME}X"));
    assert_eq!(stage.get().text().lines().nth(38), Some("XLine 38"));
    assert_eq!(stage.show().len(), 40);

    let mut stage = editor_with(&"This is a long line that will wrap.\n".repeat(20), editor().fill(), 30, 12);
    for _ in 0..30 {
        assert_eq!(stage.show().len(), 12);
        assert!((1..11).contains(&stage.cursor().0));
        stage.keys(DOWN);
    }
}

#[test]
fn pasted_text_is_shown_short() {
    let mut stage = Stage::new(editor(), 40, 24);
    stage.keys("look: ");
    stage.keys(&format!("\x1b[200~{}\x1b[201~", numbered(15).replace('\n', "\r")));
    assert_eq!(stage.show()[1], "look: [paste #1 +15 lines]");
    assert_eq!(stage.get().text(), format!("look: {}", numbered(15)));
    assert_eq!(stage.cursor(), (1, 26));
    stage.keys("\x7f");
    assert_eq!(stage.get().text(), "look: ");
}

#[test]
fn up_and_down_go_through_history() {
    let mut stage = Stage::new(editor(), 40, 24);
    stage.edit(|editor| editor.set_history(vec!["first".into(), "second\nline".into()]));
    stage.keys("draft");
    stage.keys(UP);
    assert_eq!(stage.get().text(), "second\nline");
    stage.keys(UP);
    assert_eq!(stage.get().text(), "second\nline", "first goes up a line");
    stage.keys(UP);
    assert_eq!(stage.get().text(), "first");
    stage.keys(UP);
    assert_eq!(stage.get().text(), "first");
    assert_eq!(stage.cursor(), (1, 0));
    stage.keys(&format!("{DOWN}{DOWN}"));
    assert_eq!(stage.get().text(), "draft");
    stage.keys(DOWN);
    assert_eq!(stage.cursor(), (1, 5));
}

#[test]
fn completions_replace_the_word_before_the_cursor() {
    let mut stage = Stage::new(editor(), 40, 24);
    stage.keys("see @ma now");
    stage.keys(&LEFT.repeat(4));
    assert_eq!(stage.get().before_cursor(), "see @ma");
    stage.edit(|editor| editor.complete(3, "src/main.rs"));
    assert_eq!(stage.get().text(), "see src/main.rs now");
    stage.keys("!");
    assert_eq!(stage.get().text(), "see src/main.rs! now");
}

#[test]
fn an_input_scrolls_sideways() {
    let input = Input::new().on_submit(|text| text).on_change(|text| format!("now {text}"));
    let mut stage = Stage::new(input.placeholder("name"), 10, 5);
    assert_eq!(stage.show(), ["> name"]);
    stage.keys("abcdefghij");
    assert_eq!(stage.show(), ["> defghij"]);
    assert_eq!(stage.cursor(), (0, 9));
    stage.keys(HOME);
    assert_eq!(stage.show(), ["> abcdefgh"]);
    assert_eq!(stage.cursor(), (0, 2));
    stage.ui.take_messages();
    stage.keys("\x05\x7f\r");
    assert_eq!(stage.ui.take_messages(), ["now abcdefghij", "now abcdefghi", "abcdefghi"]);
    assert_eq!(stage.keys(&format!("{UP}{DOWN}\x1b")), [false, false, false]);
    stage.edit(|input| input.set_text(""));
    stage.keys("\x1b[200~a\r\nb\n\x1b[201~");
    assert_eq!(stage.get().text(), "a b");
}

#[test]
fn secrets_are_masked() {
    let mut stage = Stage::new(Input::<String>::new().mask('•'), 20, 5);
    stage.keys("geheim");
    assert_eq!(stage.show(), ["> ••••••"]);
    stage.keys(LEFT);
    assert_eq!(stage.cursor(), (0, 7));
    assert_eq!(stage.get().text(), "geheim");
}

fn choices() -> Vec<Choice> {
    ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta"]
        .iter()
        .enumerate()
        .map(|(index, name)| Choice::new(*name).description(format!("Greek letter {index}")))
        .collect()
}

fn select() -> Select<String> {
    Select::new(choices()).rows(3).on_choose(|index| format!("chose {index}")).on_move(|index| format!("at {index}"))
}

#[test]
fn a_list_keeps_the_selection_in_view() {
    let mut stage = Stage::new(select(), 40, 24);
    assert_eq!(
        stage.show(),
        ["→ alpha  Greek letter 0", "  beta   Greek letter 1", "  gamma  Greek letter 2", "  (1/7)"]
    );
    stage.keys(&format!("{DOWN}{DOWN}"));
    assert_eq!(stage.show()[1], "→ gamma  Greek letter 2");
    stage.keys(&format!("{UP}{UP}{UP}"));
    assert_eq!(stage.show()[2..], ["→ eta      Greek letter 6", "  (7/7)"]);
    stage.keys("\r");
    assert_eq!(stage.ui.take_messages(), ["at 1", "at 2", "at 1", "at 0", "at 6", "chose 6"]);
    assert_eq!(stage.keys("\x1bx "), [false, false], "keys it has no use for");
}

#[test]
fn a_narrow_list_leaves_descriptions_out() {
    let mut stage = Stage::new(select(), 12, 24);
    assert_eq!(stage.show(), ["→ alpha", "  beta", "  gamma", "  (1/7)"]);
    let mut stage = Stage::new(Select::<String>::new([Choice::new("a very long\nlabel")]), 12, 24);
    assert_eq!(stage.show(), ["→ a very lo…"]);
}

#[test]
fn a_filter_finds_the_best_matches() {
    let mut stage = Stage::new(select(), 40, 24);
    stage.edit(|select| select.set_filter("eta"));
    let names = |stage: &mut Stage<Select<String>>| -> Vec<String> {
        stage
            .show()
            .iter()
            .map(|line| line.trim_start_matches(['→', ' ']).split(' ').next().unwrap().to_owned())
            .collect()
    };
    assert_eq!(names(&mut stage)[..1], ["eta"]);
    assert_eq!(stage.get().selected(), Some(6));
    stage.edit(|select| select.set_filter("nothing"));
    assert_eq!(stage.show(), ["  Nothing found"]);
    assert_eq!(stage.keys("\r"), [false]);
}

#[test]
fn several_choices_can_be_checked() {
    let mut stage = Stage::new(select().multiple(), 40, 24);
    stage.keys(&format!(" {DOWN}{DOWN} "));
    assert_eq!(stage.get().checked().collect::<Vec<_>>(), [0, 2]);
    assert_eq!(stage.show()[1], "→ ● gamma  Greek letter 2");
    let click = Mouse { kind: MouseKind::Press(MouseButton::Left), row: 0, column: 4, mods: Default::default() };
    stage.ui.handle(&Event::Mouse(click), stage.now);
    assert_eq!(stage.get().checked().collect::<Vec<_>>(), [0, 1, 2]);
}

#[test]
fn a_loader_moves_by_itself() {
    let mut stage = Stage::new(Loader::new("Working").frames(["a", "b"], Duration::from_millis(100)), 10, 5);
    assert_eq!(stage.show(), ["a Working"]);
    stage.now = stage.ui.next_frame().expect("another frame");
    assert_eq!(stage.show(), ["b Working"]);
    stage.edit(|loader| loader.finish("✓"));
    assert_eq!(stage.show(), ["✓ Working"]);
    assert_eq!(stage.ui.next_frame(), None);
}

#[test]
fn a_bar_shows_eighths() {
    let mut stage = Stage::new(Progress::new(0.5).max_columns(5), 20, 5);
    assert_eq!(stage.show(), ["██▌░░"]);
    stage.edit(|progress| progress.set_label(kosmo_tui::Line::plain("50%")));
    assert_eq!(stage.show(), ["██▌░░ 50%"]);
    for (done, bar) in [(0.0, "░░░░░"), (1.0, "█████"), (7.0, "█████"), (f64::NAN, "░░░░░")]
    {
        stage.edit(|progress| progress.set(done));
        assert_eq!(stage.show(), [format!("{bar} 50%")]);
    }
}
