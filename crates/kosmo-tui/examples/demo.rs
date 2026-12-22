//! A conversation with somebody who only talks about themselves: `cargo run --example demo [-- --fullscreen]`.

use std::io;
use std::time::Duration;

use kosmo_tui::widgets::{Choice, Editor, Loader, Markdown, Select, Text};
use kosmo_tui::{
    App, Border, BorderPattern, Chord, Color, Edges, Event, Handle, Line, Mode, NodeId, Placement, Step, Style,
    StyleSheet,
};

const ANSWER: &str = "\
## What this is

A demo of **kosmo-tui**. This text arrives *bit by bit*, and only the lines that change are drawn.

- Widgets stay in a tree
- Styles `cascade`

```rust
fn main() {
    println!(\"Hello from {}\", \"a terminal\"); // coloured
}
```

| Key | Does |
| --- | --- |
| Enter | sends |
| Shift+Enter, Alt+Enter | new line |
| Ctrl+P | opens a list |
| Ctrl+Z | stops the program for a while |
| Ctrl+C | ends it |
";

enum Message {
    Send(String),
    Pick(usize),
}

fn sheet() -> StyleSheet {
    StyleSheet::defaults()
        .rule(".you", Style::new().fg(Color::CYAN).padding(Edges::new(1, 0, 0, 0)))
        .rule(".answer", Style::new().padding(Edges::new(1, 0, 0, 2)))
        .rule(".hint", Style::new().fg(Color::GRAY))
        .rule(".dialog", Style::new().border(Border::all().pattern(BorderPattern::ROUNDED)).padding(Edges::xy(1, 0)))
}

struct Answer {
    markdown: Handle<Markdown>,
    loader: Handle<Loader>,
    rest: &'static str,
}

pub async fn run(mode: Mode) -> io::Result<()> {
    let mut app: App<Message> = App::open(mode, sheet())?;
    let ui = &mut app.ui;
    let root = ui.root();
    let talk = if mode == Mode::Fullscreen { ui.add_scroll(root) } else { ui.add_container(root) };
    if mode == Mode::Fullscreen {
        ui.set_fill(talk, true);
    }
    let status = ui.add_container(root);
    let editor = ui.add(root, Editor::new().placeholder("Say something").on_submit(Message::Send));
    let hint = ui.add(root, Text::new("Ctrl+P list · Ctrl+C end").truncated());
    ui.set_classes(hint, &["hint"]);
    ui.focus(editor);

    let mut answer: Option<Answer> = None;
    let mut dialog: Option<NodeId> = None;
    let mut ticks = tokio::time::interval(Duration::from_millis(15));
    loop {
        let step = tokio::select! {
            step = app.next() => step?,
            _ = ticks.tick(), if answer.is_some() => {
                if let Some(Answer { markdown, loader, rest }) = &mut answer {
                    let end = rest.char_indices().nth(4).map_or(rest.len(), |(end, _)| end);
                    app.ui.edit(*markdown, |markdown| markdown.push(&rest[..end]));
                    *rest = &rest[end..];
                    if rest.is_empty() {
                        app.ui.remove(*loader);
                        answer = None;
                    }
                }
                continue;
            }
        };
        let ui = &mut app.ui;
        match step {
            Step::Message(Message::Send(text)) if !text.trim().is_empty() && answer.is_none() => {
                ui.edit(editor, |editor| {
                    editor.add_to_history(&text);
                    editor.set_text("");
                });
                let you = ui.add(talk, Text::new(format!("❯ {text}")));
                ui.set_classes(you, &["you"]);
                let markdown = ui.add(talk, Markdown::default());
                ui.set_classes(markdown, &["answer"]);
                let loader = ui.add(status, Loader::new("Thinking about myself…"));
                answer = Some(Answer { markdown, loader, rest: ANSWER });
            }
            Step::Message(Message::Send(_)) => {}
            Step::Message(Message::Pick(index)) => {
                ui.edit(editor, |editor| editor.insert(["mercury", "venus", "earth"][index]));
                dialog.take().into_iter().for_each(|dialog| ui.close_overlay(dialog));
            }
            Step::Event(Event::Key(key)) if key.is(Chord::ctrl('c')) => break,
            Step::Event(Event::Key(key)) if key.is(Chord::ctrl('z')) => app.stop().await?,
            Step::Event(Event::Key(key)) if key.is(Chord::ctrl('p')) && dialog.is_none() => {
                let node = ui.open_overlay(Placement::DIALOG);
                ui.set_classes(node, &["dialog"]);
                ui.add(node, Text::styled([Line::plain("Insert a planet")]));
                let planets = [("Mercury", "closest"), ("Venus", "hottest"), ("Earth", "wettest")];
                let choices = planets.map(|(name, about)| Choice::new(name).description(about));
                let list = ui.add(node, Select::new(choices).on_choose(Message::Pick));
                ui.focus(list);
                dialog = Some(node);
            }
            Step::Event(Event::Key(key)) if key.is(Chord::key(kosmo_tui::KeyCode::Escape)) => {
                dialog.take().into_iter().for_each(|dialog| ui.close_overlay(dialog));
            }
            Step::Event(_) => {}
            Step::Closed => return Ok(()),
        }
    }
    app.finish()
}

#[allow(dead_code)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let fullscreen = std::env::args().any(|arg| arg == "--fullscreen");
    run(if fullscreen { Mode::Fullscreen } else { Mode::Inline }).await
}
