//! Text beside a sign: what the user said, notices, warnings.

use kosmo_tui::{Event, EventCx, Line, MouseButton, MouseKind, RenderCx, Span, TextStyle, Widget, wrap_text};

use super::Msg;
use crate::text;

pub struct Block {
    sign: &'static str,
    text: String,
    /// Lines that show before it is opened.
    limit: usize,
    open: bool,
}

impl Block {
    pub fn new(sign: &'static str, text: impl AsRef<str>) -> Self {
        Self { sign, text: text::visible(text.as_ref().trim()), limit: usize::MAX, open: false }
    }

    /// Shows no more than this until it is opened.
    pub fn limit(mut self, lines: usize) -> Self {
        self.limit = lines;
        self
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }
}

impl Widget<Msg> for Block {
    fn kind(&self) -> &'static str {
        "block"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let plain = TextStyle::default();
        let mut sign = Line::styled(self.sign, cx.part("sign"));
        if !self.sign.is_empty() {
            sign.push(Span::plain(" "));
        }
        let indent = sign.width();
        let room = cx.columns().saturating_sub(indent).max(1);
        let mut parts = wrap_text(&self.text, room, &plain);
        let hidden = parts.len().saturating_sub(self.limit);
        if hidden > 0 && !self.open {
            parts.truncate(self.limit);
            if self.limit == 1 {
                let first = parts.pop().unwrap_or_default().truncate(room.saturating_sub(1), "");
                parts.push(first);
                parts[0].push(Span::plain("…"));
            } else {
                parts.push(Line::styled(format!("… {hidden} more lines, Ctrl+O shows them"), plain.dim()));
            }
        }
        let mut lines = Vec::with_capacity(parts.len());
        for part in parts {
            let mut line = if lines.is_empty() { std::mem::take(&mut sign) } else { Line::blank(indent) };
            line.append(part);
            lines.push(line);
        }
        lines
    }

    fn handle(&mut self, event: &Event, _: &mut EventCx<Msg>) -> bool {
        let clicked = matches!(event, Event::Mouse(mouse) if mouse.kind == MouseKind::Press(MouseButton::Left));
        if !clicked || self.limit == usize::MAX {
            return false;
        }
        self.open = !self.open;
        true
    }
}
