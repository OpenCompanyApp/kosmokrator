use crate::highlight::{CodeStyles, Highlighter};
use crate::markdown::{MarkdownStyles, render};
use crate::text::Line;
use crate::widget::{RenderCx, Widget};

/// A Markdown document. Text can be added while it is shown; only its last block is then read again.
#[derive(Default)]
pub struct Markdown {
    text: String,
    highlighter: Highlighter,
    settled: Settled,
}

/// The blocks that cannot change any more, as lines.
#[derive(Default)]
struct Settled {
    columns: usize,
    styles: MarkdownStyles,
    /// How much of the text they are.
    end: usize,
    lines: Vec<Line>,
}

impl Markdown {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.settled = Settled::default();
    }

    /// Adds to the end of the text.
    pub fn push(&mut self, text: &str) {
        self.text.push_str(text);
    }
}

fn styles(cx: &RenderCx) -> MarkdownStyles {
    MarkdownStyles {
        heading: cx.part("heading"),
        link: cx.part("link"),
        url: cx.part("url"),
        code: cx.part("code"),
        code_border: cx.part("code-border"),
        quote: cx.part("quote"),
        quote_border: cx.part("quote-border"),
        rule: cx.part("rule"),
        bullet: cx.part("bullet"),
        table_border: cx.part("table-border"),
        table_head: cx.part("table-head"),
        strong: cx.part("strong"),
        emphasis: cx.part("emphasis"),
        strike: cx.part("strike"),
        source: CodeStyles {
            keyword: cx.part("keyword"),
            string: cx.part("string"),
            number: cx.part("number"),
            comment: cx.part("comment"),
            function: cx.part("function"),
            type_name: cx.part("type"),
            inserted: cx.part("inserted"),
            deleted: cx.part("deleted"),
        },
    }
}

impl<M: 'static> Widget<M> for Markdown {
    fn kind(&self) -> &'static str {
        "markdown"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let (columns, styles) = (cx.columns(), styles(cx));
        if self.settled.columns != columns || self.settled.styles != styles {
            self.settled = Settled { columns, styles, ..Settled::default() };
        }
        let settled = &mut self.settled;
        let tail = &self.text[settled.end..];
        let blocks = render(tail, columns, &settled.styles, &mut self.highlighter);
        // Once another block follows, and its first line is complete, a block cannot change any more.
        let open = blocks.iter().rposition(|block| tail[block.start..].contains('\n')).unwrap_or(0);
        let open_start = blocks.get(open).map_or(0, |block| block.start);
        let add = |lines: &mut Vec<Line>, block: Vec<Line>| {
            if !lines.is_empty() && !block.is_empty() {
                lines.push(Line::new());
            }
            lines.extend(block);
        };
        let mut blocks = blocks.into_iter();
        blocks.by_ref().take(open).for_each(|block| add(&mut settled.lines, block.lines));
        settled.end += open_start;
        let mut lines = settled.lines.clone();
        blocks.for_each(|block| add(&mut lines, block.lines));
        lines
    }
}
