//! A terminal interface toolkit.
//!
//! Widgets live in a tree and stay there; the tree renders to styled lines, and only the lines that changed are sent
//! to the terminal. It draws either inline, leaving finished output in the terminal's own scrollback, or fullscreen.
//!
//! Much of the design and many rules, from the style cascade to the editor's keys, are ported from the Symfony TUI
//! component by Fabien Potencier and the Symfony contributors (see `LICENSE`).

mod ansi;
#[cfg(feature = "tokio")]
mod app;
mod border;
mod color;
#[cfg(feature = "tokio")]
mod events;
mod highlight;
mod input;
mod lines;
mod markdown;
mod screen;
mod sheet;
mod style;
mod terminal;
mod text;
mod tree;
mod tty;
mod ui;
mod widget;
pub mod widgets;

#[cfg(feature = "tokio")]
pub use app::{App, Step};
pub use border::{Border, BorderPattern, Fill};
pub use color::{Color, ColorDepth};
#[cfg(feature = "tokio")]
pub use events::{Events, Input};
pub use highlight::{CodeStyles, Highlighter};
pub use input::{Chord, Event, InputParser, Key, KeyCode, KeyKind, Mods, Mouse, MouseButton, MouseKind, Reply};
pub use lines::Lines;
pub use screen::{Mode, Screen};
pub use sheet::StyleSheet;
pub use style::{Align, CursorShape, Direction, Edges, Style};
pub use terminal::{Terminal, VirtualTerminal};
pub use text::{Attr, Line, Span, TAB_WIDTH, TextStyle, clean, split_lines, width, wrap_chunks, wrap_text};
pub use tree::{Handle, NodeId, Rect};
pub use tty::Tty;
pub use ui::{Frame, Placement, ScrollPosition, Size, Ui};
pub use widget::{Cursor, EventCx, RenderCx, Widget};
