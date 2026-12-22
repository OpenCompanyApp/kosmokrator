use crate::border::Border;
use crate::color::Color;
use crate::text::{Attr, TextStyle};

/// Space on the four sides of a box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
    pub left: usize,
}

impl Edges {
    pub const fn new(top: usize, right: usize, bottom: usize, left: usize) -> Self {
        Self { top, right, bottom, left }
    }

    pub const fn all(value: usize) -> Self {
        Self::new(value, value, value, value)
    }

    /// `x` on the left and right, `y` above and below.
    pub const fn xy(x: usize, y: usize) -> Self {
        Self::new(y, x, y, x)
    }

    pub const fn horizontal(self) -> usize {
        self.left + self.right
    }

    pub const fn vertical(self) -> usize {
        self.top + self.bottom
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

impl Align {
    /// The offset that puts something in its place, given the room left over.
    pub(crate) fn offset(self, room: usize) -> usize {
        match self {
            Self::Start => 0,
            Self::Center => room / 2,
            Self::End => room,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

impl CursorShape {
    pub(crate) fn code(self) -> u8 {
        match self {
            Self::Block => 2,
            Self::Underline => 4,
            Self::Bar => 6,
        }
    }
}

/// How a widget looks and how it lays out its children. Whatever isn't set comes from the next style in the cascade.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub text: TextStyle,
    pub padding: Option<Edges>,
    pub border: Option<Border>,
    pub direction: Option<Direction>,
    /// Rows between stacked children, or columns between children side by side.
    pub gap: Option<usize>,
    pub hidden: Option<bool>,
    pub cursor: Option<CursorShape>,
    /// Where the text as a block sits in the widget.
    pub text_align: Option<Align>,
    pub max_columns: Option<usize>,
    /// Where the children as a block sit in a container.
    pub align: Option<Align>,
    pub vertical_align: Option<Align>,
    /// The widget's share of a row's free columns; 0 takes only what its content needs.
    pub flex: Option<usize>,
}

macro_rules! setters {
    ($($name:ident: $type:ty),* $(,)?) => {
        $(pub fn $name(mut self, value: $type) -> Self {
            self.$name = Some(value);
            self
        })*
    };
}

impl Style {
    pub fn new() -> Self {
        Self::default()
    }

    setters! {
        padding: Edges, border: Border, direction: Direction, gap: usize, hidden: bool, cursor: CursorShape,
        text_align: Align, max_columns: usize, align: Align, vertical_align: Align, flex: usize,
    }

    pub fn text(mut self, text: TextStyle) -> Self {
        self.text = text;
        self
    }

    pub fn fg(mut self, color: Color) -> Self {
        self.text.fg = Some(color);
        self
    }

    pub fn bg(mut self, color: Color) -> Self {
        self.text.bg = Some(color);
        self
    }

    /// Turns an attribute on, or off where an earlier style turned it on.
    pub fn attr(mut self, attr: Attr, on: bool) -> Self {
        self.text.set(attr, Some(on));
        self
    }

    pub fn bold(self) -> Self {
        self.attr(Attr::Bold, true)
    }

    pub fn dim(self) -> Self {
        self.attr(Attr::Dim, true)
    }

    pub fn italic(self) -> Self {
        self.attr(Attr::Italic, true)
    }

    pub fn underline(self) -> Self {
        self.attr(Attr::Underline, true)
    }

    pub fn strike(self) -> Self {
        self.attr(Attr::Strike, true)
    }

    pub fn reverse(self) -> Self {
        self.attr(Attr::Reverse, true)
    }

    /// Lays `over` on top: what it sets wins.
    pub fn merge(&mut self, over: &Self) {
        self.text = over.text.inside(&self.text);
        macro_rules! take {
            ($($name:ident),*) => { $(if over.$name.is_some() { self.$name.clone_from(&over.$name); })* };
        }
        take!(padding, border, direction, gap, hidden, cursor, text_align, max_columns, align, vertical_align, flex);
    }

    /// Columns and rows the border and padding take.
    pub(crate) fn chrome(&self) -> Edges {
        let padding = self.padding.unwrap_or_default();
        let border = self.border.as_ref().map(|border| border.width).unwrap_or_default();
        Edges::new(
            padding.top + border.top,
            padding.right + border.right,
            padding.bottom + border.bottom,
            padding.left + border.left,
        )
    }
}
