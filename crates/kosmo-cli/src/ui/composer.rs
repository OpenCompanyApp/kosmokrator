//! Where the user writes, with completions for commands, recipes and files.

use std::rc::Rc;

use kosmo_tui::{
    Chord, Event, EventCx, Key, KeyCode, Line, RenderCx, Widget,
    widgets::{Choice, Editor, Select},
};

use super::Msg;

const ROWS: usize = 8;

/// Something that can be completed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// What is written, with its sign: `/model`, `:review`, `@src/main.rs`.
    pub text: String,
    pub description: String,
    /// Other names it is found by.
    pub keywords: String,
    /// It is complete as it is, so choosing it also sends it.
    pub sends: bool,
}

struct List {
    items: Rc<[Completion]>,
    select: Select<Msg>,
    /// Bytes before the cursor that the choice replaces.
    typed: usize,
}

pub struct Composer {
    editor: Editor<Msg>,
    /// Commands and recipes.
    words: Rc<[Completion]>,
    files: Rc<[Completion]>,
    list: Option<List>,
    /// The user closed the list for this word.
    dismissed: Option<String>,
}

impl Composer {
    pub fn new(words: Vec<Completion>) -> Self {
        let mut editor = Editor::new().placeholder(PLACEHOLDER).on_submit(Msg::Submit).on_change(|| Msg::Typed);
        // Ctrl+P is for the list of everything.
        editor.keys().unbind(Chord::ctrl('p'));
        // These are for the conversation.
        editor.keys().unbind(Chord::key(KeyCode::PageUp));
        editor.keys().unbind(Chord::key(KeyCode::PageDown));
        Self { editor, words: words.into(), files: Rc::default(), list: None, dismissed: None }
    }

    pub fn text(&self) -> String {
        self.editor.text()
    }

    pub fn set_text(&mut self, text: &str) {
        self.editor.set_text(text);
        self.list = None;
    }

    pub fn is_empty(&self) -> bool {
        self.editor.is_empty()
    }

    pub fn set_history(&mut self, entries: Vec<String>) {
        self.editor.set_history(entries);
    }

    pub fn remember(&mut self, text: &str) {
        self.editor.add_to_history(text);
    }

    pub fn set_files(&mut self, files: Vec<String>) {
        let files = files.into_iter().map(|path| Completion {
            text: format!("@{path}"),
            description: String::new(),
            keywords: String::new(),
            sends: false,
        });
        self.files = files.collect();
        self.list = None;
        self.complete();
    }

    /// Whether files are asked for that aren't known yet.
    pub fn wants_files(&self) -> bool {
        self.files.is_empty() && self.word().starts_with('@')
    }

    /// The word before the cursor.
    fn word(&self) -> &str {
        let line = self.editor.before_cursor();
        line.rfind(char::is_whitespace).map_or(line, |at| line[at..].trim_start())
    }

    /// Opens, filters or closes the list for what is before the cursor.
    fn complete(&mut self) {
        let word = self.word().to_owned();
        let at_start = self.editor.cursor().line == 0 && self.editor.before_cursor() == word;
        let items = match word.chars().next() {
            Some('/' | ':') if at_start => &self.words,
            Some('@') => &self.files,
            _ => {
                (self.list, self.dismissed) = (None, None);
                return;
            }
        };
        if self.dismissed.as_deref().is_some_and(|dismissed| word.starts_with(dismissed)) {
            self.list = None;
            return;
        }
        self.dismissed = None;
        let sign = &word[..1];
        let same = self.list.as_ref().is_some_and(|list| list.items.first().is_some_and(|c| c.text.starts_with(sign)));
        if !same {
            let items: Rc<[Completion]> = items.iter().filter(|item| item.text.starts_with(sign)).cloned().collect();
            let choices = items.iter().map(|item| {
                Choice::new(&item.text).description(&item.description).keywords(format!("{sign}{}", item.keywords))
            });
            let select = Select::new(choices).rows(ROWS);
            self.list = Some(List { items, select, typed: 0 });
        }
        if let Some(list) = &mut self.list {
            list.select.set_filter(&word);
            list.typed = word.len();
            // There is nothing to choose, or it is all there.
            let chosen = list.select.selected().map(|index| &list.items[index]);
            if chosen.is_none_or(|item| item.text == word && !item.sends) {
                self.list = None;
            }
        }
    }

    fn accept(&mut self, send: bool, cx: &mut EventCx<Msg>) {
        let Some(list) = self.list.take() else { return };
        let Some(item) = list.select.selected().map(|index| &list.items[index]) else { return };
        let sends = send && item.sends;
        let space = if sends { "" } else { " " };
        self.editor.complete(list.typed, &format!("{}{space}", item.text));
        cx.emit(if sends { Msg::Submit(self.editor.text()) } else { Msg::Typed });
    }

    fn handle_list(&mut self, key: &Key, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        let Some(list) = &mut self.list else { return false };
        let is = |code| key.is(Chord::key(code));
        if is(KeyCode::Tab) {
            self.accept(false, cx);
        } else if is(KeyCode::Enter) {
            self.accept(true, cx);
        } else if is(KeyCode::Escape) {
            self.dismissed = Some(self.word().to_owned());
            self.list = None;
        } else if is(KeyCode::Up) || is(KeyCode::Down) || key.is(Chord::ctrl('n')) || key.is(Chord::ctrl('p')) {
            return list.select.handle(event, cx);
        } else {
            return false;
        }
        true
    }
}

const PLACEHOLDER: &str = "Tell KosmoKrator what to do · / commands · : recipes · @ files";

impl Widget<Msg> for Composer {
    fn kind(&self) -> &'static str {
        "composer"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let mut lines = self.editor.render(cx);
        if let Some(list) = &mut self.list {
            lines.extend(list.select.render(cx));
        }
        lines
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        if let Event::Key(key) = event
            && self.handle_list(key, event, cx)
        {
            return true;
        }
        // With nothing to delete it leaves.
        if self.is_empty() && matches!(event, Event::Key(key) if key.is(Chord::ctrl('d'))) {
            return false;
        }
        let before = self.word().to_owned();
        let used = self.editor.handle(event, cx);
        if used && self.word() != before {
            self.complete();
        }
        used
    }

    fn focusable(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use kosmo_tui::{Handle, Size, StyleSheet, Ui};

    use super::*;

    fn composer() -> (Ui<Msg>, Handle<Composer>) {
        let word = |text: &str, sends| Completion {
            text: text.to_owned(),
            description: "does it".to_owned(),
            keywords: String::new(),
            sends,
        };
        let mut ui = Ui::new(StyleSheet::new());
        let words = vec![word("/model", true), word("/goal", false), word(":review", false)];
        let composer = ui.add(ui.root(), Composer::new(words));
        ui.focus(composer);
        (ui, composer)
    }

    fn press(ui: &mut Ui<Msg>, keys: &str) {
        for key in keys.split(' ') {
            let chord: Chord = key.parse().unwrap();
            let mut key = Key::new(chord.code, chord.mods);
            if let (KeyCode::Char(char), false) = (chord.code, chord.mods.ctrl) {
                key.text = Some(char);
            }
            ui.handle(&Event::Key(key), Instant::now());
        }
    }

    fn shown(ui: &mut Ui<Msg>) -> String {
        let frame = ui.frame(Size { columns: 40, rows: 20 }, Instant::now());
        frame.lines.iter().map(|line| line.text().trim_end().to_owned() + "\n").collect()
    }

    #[test]
    fn completes_commands_and_recipes() {
        let (mut ui, composer) = composer();
        press(&mut ui, "/ m");
        assert!(shown(&mut ui).contains("/model") && !shown(&mut ui).contains("/goal"));
        ui.take_messages();
        press(&mut ui, "enter");
        assert!(matches!(ui.take_messages().as_slice(), [Msg::Submit(text)] if text == "/model"));
        ui.edit(composer, |composer| composer.set_text(""));
        press(&mut ui, ": r tab");
        assert_eq!(ui.get(composer).unwrap().text(), ":review ");
        press(&mut ui, "/ m");
        assert!(!shown(&mut ui).contains("/model"), "only at the start");
    }

    #[test]
    fn the_list_can_be_dismissed() {
        let (mut ui, composer) = composer();
        press(&mut ui, "/ escape g");
        assert!(!shown(&mut ui).contains("does it"));
        press(&mut ui, "backspace backspace / down enter");
        assert_eq!(ui.get(composer).unwrap().text(), "/goal ");
    }

    #[test]
    fn completes_files_anywhere() {
        let (mut ui, composer) = composer();
        press(&mut ui, "a space @");
        assert!(ui.get(composer).unwrap().wants_files());
        ui.edit(composer, |composer| composer.set_files(vec!["src/main.rs".into(), "README.md".into()]));
        press(&mut ui, "m a i enter b");
        assert_eq!(ui.get(composer).unwrap().text(), "a @src/main.rs b");
    }
}
