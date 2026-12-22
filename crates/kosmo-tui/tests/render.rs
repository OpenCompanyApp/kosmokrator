//! Layout and caching. Most cases come from Symfony's `RendererTest` and `LayoutEngineTest`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use kosmo_tui::widgets::Text;
use kosmo_tui::{
    Align, Border, BorderPattern, Color, CursorShape, Direction, Edges, Event, EventCx, Frame, Handle, Key, KeyCode,
    Line, Mods, Mouse, MouseButton, MouseKind, NodeId, Placement, Rect, RenderCx, ScrollPosition, Size, Style,
    StyleSheet, Ui, Widget,
};

fn ui() -> Ui<String> {
    Ui::new(StyleSheet::new())
}

fn frame(ui: &mut Ui<String>, columns: usize, rows: usize) -> Frame {
    ui.frame(Size { columns, rows }, Instant::now())
}

fn show(ui: &mut Ui<String>, columns: usize, rows: usize) -> Vec<String> {
    frame(ui, columns, rows).lines.iter().map(|line| line.text().trim_end().to_owned()).collect()
}

fn at(ui: &Ui<String>, id: impl Into<NodeId>) -> (usize, usize) {
    let rect = ui.rect(id).unwrap();
    (rect.row, rect.column)
}

/// Counts how often it is drawn, wants the keyboard and repeats what is typed.
#[derive(Clone, Default)]
struct Probe {
    drawn: Rc<Cell<usize>>,
    uses_rows: bool,
    blink: Option<Duration>,
}

impl Widget<String> for Probe {
    fn kind(&self) -> &'static str {
        "probe"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        self.drawn.set(self.drawn.get() + 1);
        if let Some(blink) = self.blink {
            cx.wake_in(blink);
        }
        if cx.focused() {
            cx.set_cursor(0, 2, CursorShape::Bar);
        }
        Line::plain(if self.uses_rows { format!("rows {}", cx.rows()) } else { "probe".into() }).wrap(cx.columns())
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<String>) -> bool {
        match event {
            Event::Key(Key { text: Some(text), .. }) => cx.emit(text.to_string()),
            Event::Mouse(mouse) if mouse.kind == MouseKind::Press(MouseButton::Left) => {
                cx.emit(format!("{}:{}", mouse.row, mouse.column));
            }
            _ => return false,
        }
        true
    }

    fn focusable(&self) -> bool {
        true
    }
}

fn boxed(edge: usize) -> Style {
    Style::new().border(Border::new(Edges::all(edge)))
}

#[test]
fn draws_again_what_changed() {
    let mut ui = ui();
    let root = ui.root();
    let text = ui.add(root, Text::new("Before"));
    assert_eq!(show(&mut ui, 40, 10), ["Before"]);
    ui.edit(text, |text| text.set("After"));
    assert_eq!(show(&mut ui, 40, 10), ["After"]);
    let second = ui.add(root, Text::new("Second"));
    assert_eq!(show(&mut ui, 40, 10), ["After", "Second"]);
    ui.insert(root, 1, Text::new("Between"));
    assert_eq!(show(&mut ui, 40, 10), ["After", "Between", "Second"]);
    ui.remove(second);
    assert_eq!(show(&mut ui, 40, 10), ["After", "Between"]);
    ui.clear(root);
    assert!(show(&mut ui, 40, 10).is_empty());
    assert!(ui.get(text).is_none());
}

#[test]
fn keeps_what_did_not_change() {
    let mut ui = ui();
    let root = ui.root();
    let (stable, tall) = (Probe::default(), Probe { uses_rows: true, ..Probe::default() });
    let changing = ui.add(root, Text::new("one"));
    let group = ui.add_container(root);
    ui.add(group, stable.clone());
    ui.add(group, tall.clone());
    frame(&mut ui, 40, 10);
    ui.edit(changing, |text| text.set("one\ntwo"));
    frame(&mut ui, 40, 10);
    assert_eq!((stable.drawn.get(), tall.drawn.get()), (1, 1));
    assert_eq!(at(&ui, group), (2, 0));
    frame(&mut ui, 40, 12);
    assert_eq!((stable.drawn.get(), tall.drawn.get()), (1, 2), "only a widget that looks at the rows depends on them");
    frame(&mut ui, 50, 12);
    assert_eq!((stable.drawn.get(), tall.drawn.get()), (2, 3));
}

#[test]
fn animations_draw_themselves_again_in_time() {
    let mut ui = ui();
    let root = ui.root();
    let blinking = Probe { blink: Some(Duration::from_millis(100)), ..Probe::default() };
    let still = Probe::default();
    ui.add(root, blinking.clone());
    ui.add(root, still.clone());
    let size = Size { columns: 20, rows: 5 };
    let start = Instant::now();
    ui.frame(size, start);
    assert_eq!(ui.next_frame(), Some(start + Duration::from_millis(100)));
    ui.frame(size, start + Duration::from_millis(50));
    assert_eq!(blinking.drawn.get(), 1);
    ui.frame(size, start + Duration::from_millis(100));
    assert_eq!((blinking.drawn.get(), still.drawn.get()), (2, 1));
}

#[test]
fn fillers_share_the_rows_that_are_left() {
    for (gap, rows, first) in [(0, 10, 5), (2, 10, 4), (0, 11, 6)] {
        let mut ui = ui();
        let root = ui.root();
        ui.set_style(root, Style::new().gap(gap));
        let boxes = ["A", "B"].map(|text| {
            let id = ui.add_container(root);
            ui.set_fill(id, true);
            ui.add(id, Text::new(text));
            id
        });
        assert_eq!(show(&mut ui, 20, rows).len(), rows);
        assert_eq!(at(&ui, boxes[1]).0, first + gap);
    }
    let mut ui = ui();
    let root = ui.root();
    let body = ui.add_container(root);
    ui.set_fill(body, true);
    ui.add(body, Text::new("Content"));
    let footer = ui.add_container(root);
    ui.set_style(footer, Style::new().padding(Edges::new(0, 0, 0, 1)));
    let leaf = ui.add(footer, Text::new("Footer"));
    let lines = show(&mut ui, 40, 20);
    assert_eq!((lines.len(), lines[0].as_str(), lines[19].as_str()), (20, "Content", " Footer"));
    assert_eq!(at(&ui, leaf), (19, 1));
}

#[test]
fn border_and_padding_take_rows_and_columns() {
    let padding = |edges| Style::new().padding(edges);
    for (style, count) in [
        (padding(Edges::new(1, 0, 1, 0)), 3),
        (boxed(1), 3),
        (boxed(1).padding(Edges::all(1)), 5),
        (boxed(1).padding(Edges::all(2)), 7),
    ] {
        let mut ui = ui();
        let root = ui.root();
        ui.set_style(root, style);
        ui.add(root, Text::new("Content"));
        assert_eq!(show(&mut ui, 40, 10).len(), count);
    }
    let mut ui = ui();
    let root = ui.root();
    ui.set_style(root, boxed(1).padding(Edges::xy(1, 0)));
    let text = ui.add(root, Text::new("ab"));
    assert_eq!(show(&mut ui, 6, 10), ["┌────┐", "│ ab │", "└────┘"]);
    assert_eq!(at(&ui, text), (1, 2));
    ui.remove(text);
    assert_eq!(show(&mut ui, 6, 10), ["┌────┐", "└────┘"]);
}

#[test]
fn tiny_places_still_work() {
    for style in
        [Style::new().padding(Edges::all(50)), boxed(9), Style::new().padding(Edges::xy(4, 0)).border(Border::all())]
    {
        let mut ui = ui();
        let root = ui.root();
        ui.set_style(root, style);
        ui.add(root, Text::new("X"));
        for columns in 1..12 {
            let frame = frame(&mut ui, columns, 5);
            assert!(frame.lines.iter().all(|line| line.width() <= columns));
        }
        assert!(show(&mut ui, 11, 5).concat().contains('X'));
    }
}

#[test]
fn hidden_widgets_leave_no_trace() {
    let mut ui = ui();
    let root = ui.root();
    ui.set_style(root, Style::new().gap(1));
    ui.add(root, Text::new("First"));
    let hidden = ui.add(root, Text::new("Hidden"));
    ui.add(root, Text::new(""));
    ui.add(root, Text::new("Second"));
    ui.set_hidden(hidden, true);
    assert_eq!(show(&mut ui, 40, 10), ["First", "", "Second"]);
    ui.set_hidden(hidden, false);
    assert_eq!(show(&mut ui, 40, 10).len(), 5);
    ui.set_hidden(root, true);
    assert!(show(&mut ui, 40, 10).is_empty());
}

#[test]
fn colours_come_from_the_surroundings() {
    let mut ui = ui();
    let root = ui.root();
    ui.set_style(root, Style::new().bg(Color::RED));
    let middle = ui.add_container(root);
    ui.set_style(middle, Style::new().bg(Color::BLUE));
    let inner = ui.add_container(middle);
    ui.set_style(inner, Style::new().border(Border::all().pattern(BorderPattern::TALL).color(Color::GREEN)));
    ui.add(inner, Text::new("Deep"));
    let frame = frame(&mut ui, 10, 10);
    for line in frame.lines.iter() {
        assert_eq!(line.width(), 10);
        assert!(line.spans().iter().all(|span| span.style.bg == Some(Color::BLUE)));
    }
    let corner = &frame.lines.iter().next().unwrap().spans()[0].style;
    assert_eq!(corner.fg, Some(Color::GREEN));
}

#[test]
fn rows_divide_their_columns() {
    let row = |columns: usize, flex: &[Option<usize>], texts: &[&str], gap: usize| {
        let mut ui = ui();
        let root = ui.root();
        ui.set_style(root, Style::new().direction(Direction::Horizontal).gap(gap));
        let handles: Vec<Handle<Text>> = texts
            .iter()
            .zip(flex)
            .map(|(text, flex)| {
                let handle = ui.add(root, Text::new(*text));
                if let Some(flex) = flex {
                    ui.set_style(handle, Style::new().flex(*flex));
                }
                handle
            })
            .collect();
        frame(&mut ui, columns, 10);
        handles
            .into_iter()
            .filter_map(|handle| ui.rect(handle))
            .map(|rect| (rect.column, rect.columns))
            .collect::<Vec<_>>()
    };
    assert_eq!(row(40, &[None, None], &["Left", "Right"], 0), [(0, 20), (20, 20)]);
    assert_eq!(row(31, &[None; 3], &["A", "B", "C"], 0), [(0, 11), (11, 10), (21, 10)]);
    assert_eq!(row(40, &[Some(0), Some(1)], &["Left", "Right"], 2), [(0, 4), (6, 34)]);
    assert_eq!(row(40, &[Some(1), Some(3)], &["Left", "Right"], 0), [(0, 10), (10, 30)]);
    assert_eq!(row(40, &[Some(2), None], &["Left", "Right"], 1), [(0, 26), (27, 13)]);
    assert_eq!(row(10, &[Some(0), Some(0), None], &["aaaaaaaaaa", "bbbbbbbbbb", "c"], 0), [(0, 4), (4, 5), (9, 1)]);
    assert_eq!(row(5, &[None; 10], &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"], 0).len(), 5);
}

#[test]
fn rows_line_up_their_children() {
    let mut ui = ui();
    let root = ui.root();
    let row = ui.add_container(root);
    ui.set_style(row, Style::new().direction(Direction::Horizontal).vertical_align(Align::Center));
    ui.add(row, Text::new("top\nmid\nbot"));
    let pane = ui.add_container(row);
    let short = ui.add(pane, Text::new("url"));
    assert_eq!(show(&mut ui, 10, 10), ["top", "mid  url", "bot"]);
    assert_eq!(at(&ui, short), (1, 5));
}

#[test]
fn content_can_be_centred() {
    let mut ui = ui();
    let root = ui.root();
    ui.set_style(root, Style::new().align(Align::Center).vertical_align(Align::Center));
    let probe = ui.add(root, Probe::default());
    ui.focus(probe);
    let frame = frame(&mut ui, 11, 5);
    assert_eq!(frame.lines.iter().map(|line| line.text()).collect::<Vec<_>>()[2].trim_end(), "   probe");
    assert_eq!(frame.lines.len(), 5);
    let cursor = frame.cursor.unwrap();
    assert_eq!((cursor.row, cursor.column), (2, 5));
}

#[test]
fn long_containers_forget_their_beginning_only_when_the_width_changes() {
    let mut ui = ui();
    let root = ui.root();
    let log = ui.add_container(root);
    ui.set_limit(log, 5);
    for index in 0..3 {
        ui.add(log, Text::new(format!("{index}")));
    }
    assert_eq!(show(&mut ui, 20, 4), ["0", "1", "2"]);
    for index in 3..10 {
        ui.add(log, Text::new(format!("{index}")));
    }
    assert_eq!(show(&mut ui, 20, 4).len(), 10);
    assert_eq!(show(&mut ui, 30, 4), ["5", "6", "7", "8", "9"]);
    ui.add(log, Text::new("10"));
    assert_eq!(show(&mut ui, 30, 4), ["5", "6", "7", "8", "9", "10"]);
}

#[test]
fn scrolls_through_a_long_list() {
    let mut ui = ui();
    let root = ui.root();
    let list = ui.add_scroll(root);
    ui.set_style(list, Style::new().gap(1));
    ui.add(root, Text::new("footer"));
    let probe = Probe::default();
    ui.add(list, probe.clone());
    for index in 1..6 {
        ui.add(list, Text::new(format!("{index}a\n{index}b")));
    }
    assert_eq!(show(&mut ui, 20, 5), ["4b", "", "5a", "5b", "footer"]);
    assert_eq!(ui.scroll_position(list), ScrollPosition::End);
    ui.scroll_by(list, -2);
    assert_eq!(show(&mut ui, 20, 5), ["", "4a", "4b", "", "footer"]);
    assert_eq!(ui.scroll_position(list), ScrollPosition::Earlier);
    assert_eq!(probe.drawn.get(), 0, "what doesn't show isn't drawn");
    ui.add(list, Text::new("new"));
    assert_eq!(show(&mut ui, 20, 5), ["", "4a", "4b", "", "footer"], "new content doesn't move the view");
    ui.scroll_by(list, 1);
    assert_eq!(show(&mut ui, 20, 5), ["4a", "4b", "", "5a", "footer"]);
    ui.scroll_by(list, 100);
    assert_eq!(show(&mut ui, 20, 5), ["5a", "5b", "", "new", "footer"]);
    assert_eq!(ui.scroll_position(list), ScrollPosition::End);
    ui.scroll_by(list, -100);
    assert_eq!(show(&mut ui, 20, 5), ["probe", "", "1a", "1b", "footer"]);
    ui.scroll_pages(list, 1);
    assert_eq!(show(&mut ui, 20, 5), ["1a", "1b", "", "2a", "footer"]);
    ui.scroll_to_end(list);
    ui.add(list, Text::new("last"));
    assert_eq!(show(&mut ui, 20, 5), ["", "new", "", "last", "footer"]);
}

#[test]
fn short_lists_need_no_scrolling() {
    let mut ui = ui();
    let root = ui.root();
    let list = ui.add_scroll(root);
    ui.add(list, Text::new("one"));
    ui.scroll_by(list, -5);
    assert_eq!(show(&mut ui, 20, 3), ["one", "", ""]);
    assert_eq!(ui.scroll_position(list), ScrollPosition::End);
}

fn press(char: char) -> Event {
    Event::Key(Key::new(KeyCode::Char(char), Mods::NONE))
}

#[test]
fn keys_go_to_the_widget_with_the_focus() {
    let mut ui = ui();
    let root = ui.root();
    let probes = [ui.add(root, Probe::default()), ui.add(root, Probe::default()), ui.add(root, Probe::default())];
    assert!(!ui.handle(&press('a'), Instant::now()));
    ui.set_hidden(probes[1], true);
    ui.move_focus(true);
    assert_eq!(ui.focused(), Some(probes[0].id()));
    ui.move_focus(true);
    assert_eq!(ui.focused(), Some(probes[2].id()));
    ui.move_focus(true);
    assert_eq!(ui.focused(), Some(probes[0].id()));
    ui.move_focus(false);
    assert!(ui.handle(&press('b'), Instant::now()));
    assert!(!ui.handle(&Event::Key(Key::new(KeyCode::Up, Mods::NONE)), Instant::now()));
    assert_eq!(ui.take_messages(), ["b"]);
    assert_eq!(frame(&mut ui, 20, 5).cursor.map(|cursor| cursor.row), Some(1));
    ui.remove(probes[2]);
    assert_eq!(ui.focused(), None);
}

#[test]
fn dialogs_float_and_hold_the_keyboard() {
    let mut ui = ui();
    let root = ui.root();
    let below = ui.add(root, Probe::default());
    for index in 0..6 {
        ui.add(root, Text::new(format!("line {index} ........")));
    }
    ui.focus(below);
    let before = frame(&mut ui, 20, 5);
    assert!(before.cursor.is_some());

    let dialog = ui.open_overlay(Placement { margin: 0, ..Placement::DIALOG });
    ui.set_style(dialog, boxed(1));
    let inside = ui.add(dialog, Probe::default());
    ui.move_focus(true);
    assert_eq!(ui.focused(), Some(inside.id()));
    let frame = frame(&mut ui, 20, 5);
    let lines: Vec<String> = frame.lines.iter().map(|line| line.text()).collect();
    assert_eq!(lines[3], "line 2┌─────┐..");
    assert_eq!(lines[4], "line 3│probe│..");
    assert_eq!(lines[2], "line 1 ........");
    let cursor = frame.cursor.unwrap();
    assert_eq!((cursor.row, cursor.column), (4, 9));
    assert_eq!(ui.rect(inside), Some(Rect { row: 4, column: 7, columns: 5, rows: 1 }));

    let click =
        |row, column| Event::Mouse(Mouse { kind: MouseKind::Press(MouseButton::Left), row, column, mods: Mods::NONE });
    assert!(ui.handle(&click(2, 9), Instant::now()));
    assert_eq!(ui.take_messages(), ["0:2"]);
    assert!(!ui.handle(&click(0, 0), Instant::now()), "the page behind a dialog doesn't react");

    ui.close_overlay(dialog);
    assert_eq!(ui.focused(), Some(below.id()));
    let after = ui.frame(Size { columns: 20, rows: 5 }, Instant::now());
    assert_eq!(after.lines.first_difference(&before.lines), None);
}

#[test]
fn a_toast_leaves_the_keyboard_alone() {
    let mut ui = ui();
    let root = ui.root();
    let probe = ui.add(root, Probe::default());
    ui.focus(probe);
    let toast = ui.open_overlay(Placement { margin: 0, ..Placement::TOAST });
    ui.add(toast, Text::new("Saved"));
    let frame = frame(&mut ui, 20, 5);
    assert_eq!(frame.lines.iter().next().unwrap().text(), "probe          Saved");
    assert!(frame.cursor.is_some());
    assert_eq!(ui.focused(), Some(probe.id()));
}

#[test]
fn the_mouse_reaches_what_is_under_it() {
    let mut ui = ui();
    let root = ui.root();
    let list = ui.add_scroll(root);
    for index in 0..20 {
        ui.add(list, Text::new(format!("{index}")));
    }
    let row = ui.add_container(root);
    ui.set_style(row, Style::new().direction(Direction::Horizontal));
    ui.add(row, Text::new("left"));
    let probe = ui.add(row, Probe::default());
    assert_eq!(show(&mut ui, 20, 5)[0], "16");
    let mouse = |kind, row, column| Event::Mouse(Mouse { kind, row, column, mods: Mods::NONE });
    assert!(ui.handle(&mouse(MouseKind::WheelUp, 1, 1), Instant::now()));
    assert_eq!(show(&mut ui, 20, 5)[0], "13");
    assert!(!ui.handle(&mouse(MouseKind::WheelUp, 4, 1), Instant::now()));
    assert!(ui.handle(&mouse(MouseKind::Press(MouseButton::Left), 4, 13), Instant::now()));
    assert_eq!(ui.take_messages(), ["0:3"]);
    assert_eq!(ui.focused(), Some(probe.id()), "a click gives the keyboard");
}

#[test]
fn a_long_conversation_is_put_together_quickly() {
    let mut ui = ui();
    let root = ui.root();
    let log = ui.add_container(root);
    for index in 0..10_000 {
        ui.add(log, Text::new(format!("message {index}\nwith a second line")));
    }
    let input = ui.add(root, Text::new("> "));
    let mut last = frame(&mut ui, 80, 24);
    let start = Instant::now();
    for index in 0..20 {
        ui.edit(input, |text| text.set(format!("> {index}")));
        let next = frame(&mut ui, 80, 24);
        assert_eq!(next.lines.first_difference(&last.lines), Some(20_000));
        last = next;
    }
    let each = start.elapsed() / 20;
    // The goal is 16 ms with optimisation; this only guards against drawing everything again.
    assert!(each < Duration::from_millis(100), "{each:?}");
    println!("{each:?} per key press");
}
