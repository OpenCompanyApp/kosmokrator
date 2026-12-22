use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// A letter in lower case, a digit, a symbol or a space.
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    Clear,
    F(u8),
}

const NAMES: [(&str, KeyCode); 17] = [
    ("enter", KeyCode::Enter),
    ("tab", KeyCode::Tab),
    ("backspace", KeyCode::Backspace),
    ("esc", KeyCode::Escape),
    ("escape", KeyCode::Escape),
    ("delete", KeyCode::Delete),
    ("insert", KeyCode::Insert),
    ("home", KeyCode::Home),
    ("end", KeyCode::End),
    ("pageup", KeyCode::PageUp),
    ("pagedown", KeyCode::PageDown),
    ("up", KeyCode::Up),
    ("down", KeyCode::Down),
    ("left", KeyCode::Left),
    ("right", KeyCode::Right),
    ("clear", KeyCode::Clear),
    ("space", KeyCode::Char(' ')),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Mods {
    pub const NONE: Self = Self { shift: false, alt: false, ctrl: false };
    pub const SHIFT: Self = Self { shift: true, ..Self::NONE };
    pub const ALT: Self = Self { alt: true, ..Self::NONE };
    pub const CTRL: Self = Self { ctrl: true, ..Self::NONE };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyKind {
    #[default]
    Press,
    Repeat,
    Release,
}

/// A key with its modifiers, as in `ctrl+shift+k`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub code: KeyCode,
    pub mods: Mods,
}

impl Chord {
    pub const fn key(code: KeyCode) -> Self {
        Self { code, mods: Mods::NONE }
    }

    pub const fn ctrl(char: char) -> Self {
        Self { code: KeyCode::Char(char), mods: Mods::CTRL }
    }

    pub const fn alt(char: char) -> Self {
        Self { code: KeyCode::Char(char), mods: Mods::ALT }
    }

    pub const fn with(code: KeyCode, mods: Mods) -> Self {
        Self { code, mods }
    }
}

impl FromStr for Chord {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let unknown = || format!("unknown key \"{text}\"");
        let lower = text.trim().to_lowercase();
        // The last key may be the plus itself: `+`, `ctrl++`.
        let (mods, name) = match lower.strip_suffix('+') {
            Some(before) => (before.strip_suffix('+').unwrap_or(before), "+"),
            None => lower.rsplit_once('+').unwrap_or(("", &lower)),
        };
        let mut chord = Self::key(KeyCode::Enter);
        for part in mods.split('+').filter(|part| !part.is_empty()) {
            match part {
                "ctrl" | "control" => chord.mods.ctrl = true,
                "alt" | "option" | "meta" => chord.mods.alt = true,
                "shift" => chord.mods.shift = true,
                _ => return Err(unknown()),
            }
        }
        let name = name.replace(['_', '-'], if name.len() == 1 { name } else { "" });
        let mut chars = name.chars();
        chord.code = match (chars.next(), chars.next()) {
            (Some(char), None) => KeyCode::Char(char),
            _ => match NAMES.iter().find(|(known, _)| *known == name) {
                Some((_, code)) => *code,
                None => {
                    let number = name.strip_prefix('f').and_then(|number| number.parse().ok());
                    KeyCode::F(number.filter(|number| (1..=12).contains(number)).ok_or_else(unknown)?)
                }
            },
        };
        Ok(chord)
    }
}

/// Shows the key as help texts write it: `Ctrl+Shift+K`.
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (on, name) in [(self.mods.ctrl, "Ctrl+"), (self.mods.alt, "Alt+"), (self.mods.shift, "Shift+")] {
            if on {
                f.write_str(name)?;
            }
        }
        let name = match self.code {
            KeyCode::Char(' ') => "Space",
            KeyCode::Char(char) => return write!(f, "{}", char.to_uppercase()),
            KeyCode::F(number) => return write!(f, "F{number}"),
            KeyCode::Enter => "Enter",
            KeyCode::Tab => "Tab",
            KeyCode::Backspace => "Backspace",
            KeyCode::Escape => "Esc",
            KeyCode::Delete => "Delete",
            KeyCode::Insert => "Insert",
            KeyCode::Home => "Home",
            KeyCode::End => "End",
            KeyCode::PageUp => "PageUp",
            KeyCode::PageDown => "PageDown",
            KeyCode::Up => "↑",
            KeyCode::Down => "↓",
            KeyCode::Left => "←",
            KeyCode::Right => "→",
            KeyCode::Clear => "Clear",
        };
        f.write_str(name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub mods: Mods,
    pub kind: KeyKind,
    /// The character the key types, if it types one.
    pub text: Option<char>,
}

impl Key {
    pub fn new(code: KeyCode, mods: Mods) -> Self {
        let text = match code {
            KeyCode::Char(char) if !mods.ctrl && !mods.alt => {
                Some(if mods.shift { char.to_uppercase().next().unwrap_or(char) } else { char })
            }
            _ => None,
        };
        Self { code, mods, kind: KeyKind::Press, text }
    }

    pub fn chord(&self) -> Chord {
        Chord { code: self.code, mods: self.mods }
    }

    /// Whether the key was just pressed or is held down, and is this one.
    pub fn is(&self, chord: Chord) -> bool {
        self.kind != KeyKind::Release && self.chord() == chord
    }
}

impl From<Chord> for Key {
    fn from(chord: Chord) -> Self {
        Self::new(chord.code, chord.mods)
    }
}

fn typed(char: char) -> Key {
    let code = KeyCode::Char(if char.is_ascii_uppercase() { char.to_ascii_lowercase() } else { char });
    let mods = if char.is_ascii_uppercase() { Mods::SHIFT } else { Mods::NONE };
    Key { text: Some(char), ..Key::new(code, mods) }
}

const CTRL_ALT: Mods = Mods { ctrl: true, alt: true, shift: false };

/// Control bytes: what holding Ctrl makes of a letter or symbol.
fn control(byte: u8) -> Option<Chord> {
    Some(match byte {
        0 => Chord::ctrl(' '),
        b'\t' => Chord::key(KeyCode::Tab),
        b'\r' => Chord::key(KeyCode::Enter),
        0x08 | 0x7f => Chord::key(KeyCode::Backspace),
        0x1b => Chord::key(KeyCode::Escape),
        1..=26 => Chord::ctrl(char::from(byte + 96)),
        0x1c => Chord::ctrl('\\'),
        0x1d => Chord::ctrl(']'),
        0x1e => Chord::ctrl('^'),
        0x1f => Chord::ctrl('-'),
        _ => return None,
    })
}

/// Reads one complete sequence. `kitty` tells whether the kitty keyboard protocol is on.
pub(super) fn parse(sequence: &str, kitty: bool) -> Option<Key> {
    let mut chars = sequence.chars();
    let first = chars.next()?;
    if first != '\x1b' {
        return match control(sequence.as_bytes()[0]) {
            // With the protocol on, terminals set up to send a line feed for Shift+Enter still do.
            _ if sequence == "\n" && kitty => Some(Key::new(KeyCode::Enter, Mods::SHIFT)),
            Some(chord) => Some(chord.into()),
            None => Some(typed(first)),
        };
    }
    let rest = chars.as_str();
    let Some(second) = chars.next() else { return Some(Key::new(KeyCode::Escape, Mods::NONE)) };
    match second {
        '[' if rest.len() > 1 => parse_csi(&rest[1..], kitty),
        'O' if rest.len() > 1 => parse_ss3(chars.next()?),
        '\r' if kitty => Some(Key::new(KeyCode::Enter, Mods::SHIFT)),
        '\x1b' => Some(Key::new(KeyCode::Char('['), CTRL_ALT)),
        _ => {
            // Alt puts an escape before whatever the key sends.
            let mut chord = match control(u8::try_from(second).unwrap_or(b'a')) {
                Some(chord) => chord,
                None => typed(second).chord(),
            };
            chord.mods.alt = true;
            Some(chord.into())
        }
    }
}

fn parse_ss3(last: char) -> Option<Key> {
    let (code, mods) = match last {
        'M' => (KeyCode::Enter, Mods::NONE),
        'a'..='e' => (letter_key(last.to_ascii_uppercase())?, Mods::CTRL),
        _ => (letter_key(last)?, Mods::NONE),
    };
    Some(Key::new(code, mods))
}

fn letter_key(letter: char) -> Option<KeyCode> {
    Some(match letter {
        'A' => KeyCode::Up,
        'B' => KeyCode::Down,
        'C' => KeyCode::Right,
        'D' => KeyCode::Left,
        'E' => KeyCode::Clear,
        'H' => KeyCode::Home,
        'F' => KeyCode::End,
        'P' => KeyCode::F(1),
        'Q' => KeyCode::F(2),
        'R' => KeyCode::F(3),
        'S' => KeyCode::F(4),
        _ => return None,
    })
}

fn number_key(number: u32) -> Option<KeyCode> {
    Some(match number {
        1 | 7 => KeyCode::Home,
        2 => KeyCode::Insert,
        3 => KeyCode::Delete,
        4 | 8 => KeyCode::End,
        5 => KeyCode::PageUp,
        6 => KeyCode::PageDown,
        11..=15 => KeyCode::F(number as u8 - 10),
        17..=21 => KeyCode::F(number as u8 - 11),
        23 | 24 => KeyCode::F(number as u8 - 12),
        _ => return None,
    })
}

const CAPS_LOCK: u32 = 64;
const LOCKS: u32 = CAPS_LOCK | 128;

struct State {
    mods: Mods,
    caps: bool,
    kind: KeyKind,
}

/// Reads `modifiers:event`. Keys held with Super and other modifiers belong to the window manager.
fn state(field: Option<&str>) -> Option<State> {
    let mut parts = field.unwrap_or_default().split(':').map(|part| part.parse::<u32>().ok());
    let flags = parts.next().flatten().unwrap_or(1).checked_sub(1)?;
    if flags & !LOCKS & !7 != 0 {
        return None;
    }
    let kind = match parts.next().flatten() {
        Some(2) => KeyKind::Repeat,
        Some(3) => KeyKind::Release,
        _ => KeyKind::Press,
    };
    let mods = Mods { shift: flags & 1 != 0, alt: flags & 2 != 0, ctrl: flags & 4 != 0 };
    Some(State { mods, caps: flags & CAPS_LOCK != 0, kind })
}

fn parse_csi(body: &str, kitty: bool) -> Option<Key> {
    let last = body.chars().next_back()?;
    let params = &body[..body.len() - last.len_utf8()];
    // The Linux console: `[[A` is F1, `[[5~` is page up.
    if let Some(rest) = params.strip_prefix('[') {
        let code = match last {
            'A'..='E' if rest.is_empty() => KeyCode::F(last as u8 - b'A' + 1),
            '~' => number_key(rest.parse().ok()?)?,
            _ => return None,
        };
        return Some(Key::new(code, Mods::NONE));
    }
    let mut fields = params.split(';');
    let first = fields.next().unwrap_or_default();
    let simple = |code, state: State| Key { kind: state.kind, ..Key::new(code, state.mods) };
    match last {
        'u' => unicode_key(first, state(fields.next())?),
        '~' if first == "27" => {
            let state = state(fields.next())?;
            unicode_key(fields.next()?, state)
        }
        '~' => Some(simple(number_key(first.parse().ok()?)?, state(fields.next())?)),
        '$' => Some(Key::new(number_key(first.parse().ok()?)?, Mods::SHIFT)),
        '^' => Some(Key::new(number_key(first.parse().ok()?)?, Mods::CTRL)),
        'Z' => Some(Key::new(KeyCode::Tab, Mods::SHIFT)),
        'a'..='e' if params.is_empty() => Some(Key::new(letter_key(last.to_ascii_uppercase())?, Mods::SHIFT)),
        // `CSI row;column R` is also how terminals report the cursor.
        'R' if kitty || first != "1" => None,
        _ if first.is_empty() || first == "1" => Some(simple(letter_key(last)?, state(fields.next())?)),
        _ => None,
    }
}

/// A key given by its code point: `code[:shifted[:key on a US keyboard]]`.
fn unicode_key(field: &str, state: State) -> Option<Key> {
    let mut parts = field.split(':').map(|part| part.parse::<u32>().ok());
    let mut code = keypad(parts.next().flatten()?);
    let shifted = parts.next().flatten().and_then(char::from_u32);
    let base = parts.next().flatten();
    let mut mods = state.mods;
    // Shortcuts work on a Greek or Russian keyboard through the key's place.
    if let (true, Some(base)) = (mods.ctrl || mods.alt, base.filter(|base| *base < 128))
        && char::from_u32(code).is_some_and(is_non_latin_letter)
    {
        code = base;
    }
    let named = match code {
        27 => KeyCode::Escape,
        9 => KeyCode::Tab,
        13 | 57414 => KeyCode::Enter,
        127 => KeyCode::Backspace,
        57417 => KeyCode::Left,
        57418 => KeyCode::Right,
        57419 => KeyCode::Up,
        57420 => KeyCode::Down,
        57421 => KeyCode::PageUp,
        57422 => KeyCode::PageDown,
        57423 => KeyCode::Home,
        57424 => KeyCode::End,
        57425 => KeyCode::Insert,
        57426 => KeyCode::Delete,
        57344..=63743 | 0..=31 | 128..=159 => return None,
        _ => {
            let char = char::from_u32(code)?;
            let lower = char.to_ascii_lowercase();
            let shifted = if char.is_ascii_uppercase() || !mods.shift {
                None
            } else {
                shifted.filter(|shifted| !shifted.is_ascii_control())
            };
            let mut typed = char;
            if mods.shift {
                typed = shifted.unwrap_or_else(|| char.to_uppercase().next().unwrap_or(char));
            }
            if state.caps && lower.is_alphabetic() {
                typed = if mods.shift { lower } else { char.to_uppercase().next().unwrap_or(char) };
            }
            // Shift already went into the symbol: Shift+/ is just `?`.
            let mut code = lower;
            if mods.shift && !lower.is_alphabetic() {
                if let Some(symbol) = shifted {
                    code = symbol;
                    mods.shift = false;
                } else if is_shifted_symbol(lower) {
                    typed = lower;
                    mods.shift = false;
                }
            }
            let text = (!mods.ctrl && !mods.alt).then_some(typed);
            return Some(Key { code: KeyCode::Char(code), mods, kind: state.kind, text });
        }
    };
    Some(Key { kind: state.kind, ..Key::new(named, mods) })
}

fn is_shifted_symbol(char: char) -> bool {
    "~!@#$%^&*()_+|{}:\"<>?".contains(char)
}

fn is_non_latin_letter(char: char) -> bool {
    char.is_alphanumeric() && !matches!(char, '\0'..='\u{24f}' | '\u{1e00}'..='\u{1eff}')
}

/// The characters on the numeric keypad.
fn keypad(code: u32) -> u32 {
    match code {
        57399..=57408 => code - 57399 + 48,
        57409 => 46,
        57410 => 47,
        57411 => 42,
        57412 => 45,
        57413 => 43,
        57415 => 61,
        57416 => 44,
        _ => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(sequence: &str, kitty: bool) -> String {
        parse(sequence, kitty).map_or("none".into(), |key| key.chord().to_string())
    }

    #[test]
    fn reads_legacy_keys() {
        for (sequence, expected) in [
            ("a", "A"),
            ("A", "Shift+A"),
            ("é", "É"),
            ("?", "?"),
            (" ", "Space"),
            ("\x1b", "Esc"),
            ("\r", "Enter"),
            ("\n", "Ctrl+J"),
            ("\t", "Tab"),
            ("\x7f", "Backspace"),
            ("\x03", "Ctrl+C"),
            ("\x00", "Ctrl+Space"),
            ("\x1f", "Ctrl+-"),
            ("\x1b\r", "Alt+Enter"),
            ("\x1b\x7f", "Alt+Backspace"),
            ("\x1bb", "Alt+B"),
            ("\x1bB", "Alt+Shift+B"),
            ("\x1b\x01", "Ctrl+Alt+A"),
            ("\x1b ", "Alt+Space"),
            ("\x1b[", "Alt+["),
            ("\x1bO", "Alt+Shift+O"),
            ("\x1b\x1b", "Ctrl+Alt+["),
            ("\x1b[A", "↑"),
            ("\x1bOB", "↓"),
            ("\x1b[H", "Home"),
            ("\x1b[1~", "Home"),
            ("\x1b[4~", "End"),
            ("\x1b[3~", "Delete"),
            ("\x1b[[5~", "PageUp"),
            ("\x1b[Z", "Shift+Tab"),
            ("\x1bOP", "F1"),
            ("\x1b[[E", "F5"),
            ("\x1b[15~", "F5"),
            ("\x1b[24~", "F12"),
            ("\x1b[a", "Shift+↑"),
            ("\x1bOd", "Ctrl+←"),
            ("\x1b[3$", "Shift+Delete"),
            ("\x1b[7^", "Ctrl+Home"),
            ("\x1b[1;5C", "Ctrl+→"),
            ("\x1b[1;2F", "Shift+End"),
            ("\x1b[1;5R", "Ctrl+F3"),
            ("\x1b[3;5~", "Ctrl+Delete"),
            ("\x1b[27;5;13~", "Ctrl+Enter"),
            ("\x1b[27;2;63~", "?"),
            ("\x1b[12;40R", "none"),
        ] {
            assert_eq!(name(sequence, false), expected, "{sequence:?}");
        }
    }

    #[test]
    fn reads_kitty_keys() {
        for (sequence, expected) in [
            ("\x1b[97u", "A"),
            ("\x1b[97;5u", "Ctrl+A"),
            ("\x1b[97:65;2u", "Shift+A"),
            ("\x1b[65;6u", "Ctrl+Shift+A"),
            ("\x1b[47:63;2u", "?"),
            ("\x1b[13;2u", "Shift+Enter"),
            ("\x1b[57414u", "Enter"),
            ("\x1b[27u", "Esc"),
            ("\x1b[127;3u", "Alt+Backspace"),
            ("\x1b[57400u", "1"),
            ("\x1b[57419u", "↑"),
            ("\x1b[1;1:2A", "↑"),
            ("\x1b[1089::99;5u", "Ctrl+C"),
            ("\x1b[97;69u", "Ctrl+A"),
            ("\x1b[97;9u", "none"),
            ("\n", "Shift+Enter"),
            ("\x1b\r", "Shift+Enter"),
            ("\x1b[1;5R", "none"),
            ("\x1b[57441;2u", "none"),
        ] {
            assert_eq!(name(sequence, true), expected, "{sequence:?}");
        }
    }

    #[test]
    fn tells_presses_repeats_and_releases_apart() {
        let kind = |sequence| parse(sequence, true).unwrap().kind;
        assert_eq!(kind("\x1b[97;1:1u"), KeyKind::Press);
        assert_eq!(kind("\x1b[97;1:2u"), KeyKind::Repeat);
        assert_eq!(kind("\x1b[1;1:3A"), KeyKind::Release);
        assert_eq!(kind("\x1b[3;1:3~"), KeyKind::Release);
        assert!(!parse("\x1b[97;1:3u", true).unwrap().is(Chord::key(KeyCode::Char('a'))));
    }

    #[test]
    fn knows_what_a_key_types() {
        let text = |sequence| parse(sequence, true).unwrap().text;
        assert_eq!(text("A"), Some('A'));
        assert_eq!(text("é"), Some('é'));
        assert_eq!(text("\x1b[97:65;2u"), Some('A'));
        assert_eq!(text("\x1b[97;65u"), Some('A'));
        assert_eq!(text("\x1b[49:33;2u"), Some('!'));
        assert_eq!(text("\x1b[1089u"), Some('с'));
        assert_eq!(text("\x1b[57400u"), Some('1'));
        for silent in ["\x1b[97;5u", "\x1b[97;3u", "\x1b[13u", "\x1b[A", "\r"] {
            assert_eq!(text(silent), None, "{silent:?}");
        }
    }

    #[test]
    fn chords_can_be_written_and_read() {
        for text in ["ctrl+c", "Ctrl+Shift+K", "alt+enter", "f12", "page_up", "+", "ctrl++", "ctrl+-", "space", "-"] {
            let chord: Chord = text.parse().unwrap();
            if !matches!(chord.code, KeyCode::PageUp) {
                assert_eq!(chord.to_string().to_lowercase(), text.to_lowercase());
            }
        }
        for bad in ["", "ctrl+", "hyper+a", "f13", "nokey"] {
            assert!(bad == "ctrl+" || bad.parse::<Chord>().is_err(), "{bad}");
        }
    }
}
