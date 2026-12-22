use crate::color::Color;
use crate::style::Edges;
use crate::text::{Attr, Line, Span, TextStyle};

/// Which colours a border character is drawn with. Block characters fill only part of their cell, so the other part
/// has to match the inside or the outside of the box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fill {
    #[default]
    Inner,
    Outer,
    OuterReversed,
    InnerReversed,
}

/// The characters of a border: rows for top, middle and bottom, each with left, middle and right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BorderPattern {
    pub chars: [[char; 3]; 3],
    pub fills: [[Fill; 3]; 3],
}

const I: Fill = Fill::Inner;
const O: Fill = Fill::Outer;
const OR: Fill = Fill::OuterReversed;
const IR: Fill = Fill::InnerReversed;

impl BorderPattern {
    pub const NONE: Self = Self::lines([[' '; 3]; 3]);
    pub const NORMAL: Self = Self::lines([['┌', '─', '┐'], ['│', ' ', '│'], ['└', '─', '┘']]);
    pub const ROUNDED: Self = Self::lines([['╭', '─', '╮'], ['│', ' ', '│'], ['╰', '─', '╯']]);
    pub const DOUBLE: Self = Self::lines([['╔', '═', '╗'], ['║', ' ', '║'], ['╚', '═', '╝']]);
    pub const TALL: Self = Self {
        chars: [['▊', '▔', '▎'], ['▊', ' ', '▎'], ['▊', '▁', '▎']],
        fills: [[OR, I, O], [OR, I, O], [OR, I, O]],
    };
    pub const WIDE: Self = Self {
        chars: [['▁', '▁', '▁'], ['▎', ' ', '▊'], ['▔', '▔', '▔']],
        fills: [[O, O, O], [I, O, IR], [O, O, O]],
    };
    pub const TALL_MEDIUM: Self = Self {
        chars: [['▌', '▆', '▌'], ['▌', ' ', '▌'], ['▌', '▂', '▌']],
        fills: [[OR, IR, O], [OR, I, O], [OR, I, O]],
    };
    pub const WIDE_MEDIUM: Self = Self {
        chars: [['▂', '▂', '▂'], ['▌', ' ', '▌'], ['▆', '▆', '▆']],
        fills: [[O, O, O], [I, I, IR], [OR, OR, OR]],
    };
    pub const TALL_LARGE: Self = Self {
        chars: [['█', '▀', '█'], ['█', ' ', '█'], ['█', '▄', '█']],
        fills: [[O, I, O], [O, I, O], [O, I, O]],
    };
    pub const WIDE_LARGE: Self = Self {
        chars: [['▄', '▄', '▄'], ['█', ' ', '█'], ['▀', '▀', '▀']],
        fills: [[O, O, O], [O, I, O], [O, O, O]],
    };

    /// A border of thin lines.
    pub const fn lines(chars: [[char; 3]; 3]) -> Self {
        Self { chars, fills: [[Fill::Inner; 3]; 3] }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Border {
    pub width: Edges,
    pub pattern: BorderPattern,
    /// The widget's text colour when not set.
    pub color: Option<Color>,
}

impl Border {
    pub const fn new(width: Edges) -> Self {
        Self { width, pattern: BorderPattern::NORMAL, color: None }
    }

    pub const fn all() -> Self {
        Self::new(Edges::all(1))
    }

    pub const fn pattern(mut self, pattern: BorderPattern) -> Self {
        self.pattern = pattern;
        self
    }

    pub const fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    fn segment(&self, row: usize, column: usize, count: usize, inner: &TextStyle, outer: &TextStyle) -> Span {
        let fill = self.pattern.fills[row][column];
        let mut style = TextStyle::new();
        style.fg = self.color.or(inner.fg);
        style.bg = match fill {
            Fill::Inner | Fill::InnerReversed => inner.bg,
            Fill::Outer | Fill::OuterReversed => outer.bg,
        };
        if matches!(fill, Fill::InnerReversed | Fill::OuterReversed) {
            style.set(Attr::Reverse, Some(true));
        }
        Span::new(self.pattern.chars[row][column].to_string().repeat(count), style)
    }

    fn row(&self, row: usize, columns: usize, inner: &TextStyle, outer: &TextStyle) -> Line {
        Line::from([
            self.segment(row, 0, self.width.left, inner, outer),
            self.segment(row, 1, columns, inner, outer),
            self.segment(row, 2, self.width.right, inner, outer),
        ])
    }

    /// Puts the border around lines that are all `columns` wide.
    pub(crate) fn wrap(&self, lines: Vec<Line>, columns: usize, inner: &TextStyle, outer: &TextStyle) -> Vec<Line> {
        let mut out = Vec::with_capacity(lines.len() + self.width.vertical());
        out.extend(std::iter::repeat_n(self.row(0, columns, inner, outer), self.width.top));
        let left = self.segment(1, 0, self.width.left, inner, outer);
        let right = self.segment(1, 2, self.width.right, inner, outer);
        for content in lines {
            let mut line = Line::from(left.clone());
            line.append(content);
            line.push(right.clone());
            out.push(line);
        }
        out.extend(std::iter::repeat_n(self.row(2, columns, inner, outer), self.width.bottom));
        out
    }
}
