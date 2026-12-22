//! Turns what the terminal sends into events.

mod buffer;
mod key;

use crate::color::Color;

pub use buffer::InputParser;
pub use key::{Chord, Key, KeyCode, KeyKind, Mods};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Key(Key),
    /// Text pasted in one go, exactly as it came.
    Paste(String),
    Mouse(Mouse),
    /// The terminal window became active, or stopped being so.
    Active(bool),
    Reply(Reply),
}

/// An answer to a question asked at the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The terminal speaks the kitty keyboard protocol.
    Keyboard,
    /// The terminal's background colour.
    Background(Color),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Press(MouseButton),
    Release(MouseButton),
    Drag(MouseButton),
    Move,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// A mouse event. Widgets get `row` and `column` counted from their own top left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mouse {
    pub kind: MouseKind,
    pub row: usize,
    pub column: usize,
    pub mods: Mods,
}

fn parse(sequence: &str, kitty: bool) -> Option<Event> {
    if let Some(body) = sequence.strip_prefix("\x1b[") {
        if let Some(mouse) = body.strip_prefix('<') {
            return parse_mouse(mouse).map(Event::Mouse);
        }
        match body {
            "I" => return Some(Event::Active(true)),
            "O" => return Some(Event::Active(false)),
            _ if body.starts_with('?') => return body.ends_with('u').then_some(Event::Reply(Reply::Keyboard)),
            _ => {}
        }
    }
    if sequence.len() > 2 && ["\x1b]", "\x1b_", "\x1bP"].iter().any(|start| sequence.starts_with(start)) {
        let color = sequence.strip_prefix("\x1b]")?.trim_end_matches(['\x07', '\\', '\x1b']).strip_prefix("11;rgb:")?;
        return parse_x_color(color).map(|color| Event::Reply(Reply::Background(color)));
    }
    key::parse(sequence, kitty).map(Event::Key)
}

fn parse_mouse(body: &str) -> Option<Mouse> {
    let released = body.ends_with('m');
    let mut numbers = body.strip_suffix(['M', 'm'])?.split(';').map(str::parse::<usize>);
    let (Some(Ok(code)), Some(Ok(column)), Some(Ok(row))) = (numbers.next(), numbers.next(), numbers.next()) else {
        return None;
    };
    let button = match code & 3 {
        0 => Some(MouseButton::Left),
        1 => Some(MouseButton::Middle),
        2 => Some(MouseButton::Right),
        _ => None,
    };
    let kind = match (code & 0b1110_0000, button) {
        (64, Some(MouseButton::Left)) => MouseKind::WheelUp,
        (64, Some(MouseButton::Middle)) => MouseKind::WheelDown,
        (32, None) => MouseKind::Move,
        (32, Some(button)) => MouseKind::Drag(button),
        (0, Some(button)) if released => MouseKind::Release(button),
        (0, Some(button)) => MouseKind::Press(button),
        _ => return None,
    };
    let mods = Mods { shift: code & 4 != 0, alt: code & 8 != 0, ctrl: code & 16 != 0 };
    Some(Mouse { kind, row: row.checked_sub(1)?, column: column.checked_sub(1)?, mods })
}

/// `rrrr/gggg/bbbb` with one to four digits each.
fn parse_x_color(text: &str) -> Option<Color> {
    let mut parts = text.split('/').map(|part| {
        let max = 16u32.checked_pow(part.len() as u32).filter(|_| (1..=4).contains(&part.len()))? - 1;
        Some((u32::from_str_radix(part, 16).ok()? * 255 / max) as u8)
    });
    Some(Color::Rgb(parts.next()??, parts.next()??, parts.next()??))
}
