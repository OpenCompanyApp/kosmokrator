use crate::input::Event;
use crate::text::{Line, Span, width};
use crate::widget::{EventCx, RenderCx, Widget};
use crate::widgets::Bindings;
use crate::widgets::editor::{EditAction, Editing, Outcome};

/// One line of text that can be edited. It scrolls sideways when the text is longer.
pub struct Input<M> {
    editing: Editing,
    prompt: Line,
    placeholder: String,
    mask: Option<char>,
    /// Columns out of view on the left.
    scroll: usize,
    on_submit: Option<Box<dyn Fn(String) -> M>>,
    on_change: Option<Box<dyn Fn(String) -> M>>,
}

impl<M> Default for Input<M> {
    fn default() -> Self {
        Self {
            editing: Editing::default(),
            prompt: Line::plain("> "),
            placeholder: String::new(),
            mask: None,
            scroll: 0,
            on_submit: None,
            on_change: None,
        }
    }
}

impl<M> Input<M> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn prompt(mut self, prompt: Line) -> Self {
        self.prompt = prompt;
        self
    }

    /// Shown while there is no text.
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// Shows this character in place of every one of the text, for secrets.
    pub fn mask(mut self, char: char) -> Self {
        self.mask = Some(char);
        self
    }

    pub fn on_submit(mut self, message: impl Fn(String) -> M + 'static) -> Self {
        self.on_submit = Some(Box::new(message));
        self
    }

    /// The message for when the text changed or the cursor moved.
    pub fn on_change(mut self, message: impl Fn(String) -> M + 'static) -> Self {
        self.on_change = Some(Box::new(message));
        self
    }

    pub fn keys(&mut self) -> &mut Bindings<EditAction> {
        &mut self.editing.keys
    }

    pub fn text(&self) -> String {
        self.editing.document.text()
    }

    /// Replaces the text and puts the cursor at its end.
    pub fn set_text(&mut self, text: &str) {
        self.editing.document.set_text(&single(text));
        self.editing.document.move_to_end();
    }
}

fn single(text: &str) -> String {
    text.trim_end_matches(['\r', '\n']).replace("\r\n", " ").replace(['\r', '\n'], " ")
}

impl<M: 'static> Widget<M> for Input<M> {
    fn kind(&self) -> &'static str {
        "input"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let room = cx.columns().saturating_sub(self.prompt.width());
        if room == 0 {
            return vec![self.prompt.clone().truncate(cx.columns(), "")];
        }
        let document = &self.editing.document;
        let shown = document.shown(0);
        let mut text = shown.text.to_string();
        let mut cursor = width(&text[..shown.from_column(document.cursor().column)]);
        if let Some(mask) = self.mask {
            let count = |text: &str| text.chars().count();
            cursor = count(document.before_cursor()) * width(mask.encode_utf8(&mut [0; 4]));
            text = std::iter::repeat_n(mask, count(&document.text())).collect();
        }
        let mut line = self.prompt.clone();
        if document.is_empty() {
            let placeholder = Span::new(&self.placeholder, cx.part("placeholder"));
            line.push(placeholder);
            line = line.truncate(cx.columns(), "…");
        } else {
            let text = Line::plain(text);
            // One column is left for the cursor after the last character.
            self.scroll = self.scroll.clamp((cursor + 1).saturating_sub(room), cursor);
            self.scroll = self.scroll.min((text.width() + 1).saturating_sub(room));
            line.append(text.slice(self.scroll..self.scroll + room));
            cursor -= self.scroll;
        }
        if cx.focused() {
            let shape = cx.part_style("cursor").cursor.unwrap_or_default();
            cx.set_cursor(0, self.prompt.width() + cursor, shape);
        }
        vec![line]
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<M>) -> bool {
        let pasted;
        let event = match event {
            Event::Paste(text) => {
                pasted = Event::Paste(single(text));
                &pasted
            }
            Event::Key(key) if self.editing.keys.get(key) == Some(EditAction::NewLine) => return false,
            _ => event,
        };
        let text = self.editing.document.text();
        match self.editing.handle(event, usize::MAX, 1) {
            // There is one line, so up and down are for whatever is around it.
            Outcome::Ignored | Outcome::AtTop | Outcome::AtBottom => return false,
            Outcome::Nothing => {}
            Outcome::Submit => {
                let Some(message) = &self.on_submit else { return false };
                cx.emit(message(text));
            }
            Outcome::Changed => {
                if let Some(message) = &self.on_change {
                    cx.emit(message(self.editing.document.text()));
                }
            }
        }
        true
    }

    fn focusable(&self) -> bool {
        true
    }
}
