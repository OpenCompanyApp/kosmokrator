use crate::text::{Line, TextStyle, wrap_text};
use crate::widget::{RenderCx, Widget};

enum Content {
    Plain(String),
    Lines(Vec<Line>),
}

/// Text that wraps to the width it gets, or is cut off there.
pub struct Text {
    content: Content,
    truncate: bool,
}

impl Text {
    pub fn new(text: impl Into<String>) -> Self {
        Self { content: Content::Plain(text.into()), truncate: false }
    }

    /// Text with styles of its own.
    pub fn styled(lines: impl IntoIterator<Item = Line>) -> Self {
        Self { content: Content::Lines(lines.into_iter().collect()), truncate: false }
    }

    /// A program's output, with its colours.
    pub fn ansi(output: &str) -> Self {
        Self::styled(Line::from_ansi(output))
    }

    /// Cuts long lines off instead of wrapping them.
    pub fn truncated(mut self) -> Self {
        self.truncate = true;
        self
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.content = Content::Plain(text.into());
    }

    pub fn set_lines(&mut self, lines: impl IntoIterator<Item = Line>) {
        self.content = Content::Lines(lines.into_iter().collect());
    }
}

impl<M: 'static> Widget<M> for Text {
    fn kind(&self) -> &'static str {
        "text"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let columns = cx.columns();
        let plain = TextStyle::default();
        let whole = if self.truncate { usize::MAX } else { columns };
        let lines = match &self.content {
            Content::Plain(text) if text.trim().is_empty() => return Vec::new(),
            Content::Plain(text) => wrap_text(text, whole, &plain),
            Content::Lines(lines) => lines.iter().flat_map(|line| line.clone().wrap(whole)).collect(),
        };
        if self.truncate { lines.into_iter().map(|line| line.truncate(columns, "…")).collect() } else { lines }
    }
}
