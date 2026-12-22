use std::time::{Duration, Instant};

use super::{Event, parse};

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const MAX_PASTE: usize = 16 * 1024 * 1024;
const MAX_PENDING: usize = 1024 * 1024;

/// A lone escape is the Esc key unless the rest of a sequence follows right away.
const ESCAPE_WAIT: Duration = Duration::from_millis(10);
const ESCAPE_WAIT_REMOTE: Duration = Duration::from_millis(100);
/// How long other starts of a sequence may stay incomplete before they are keys.
const PENDING_WAIT: Duration = Duration::from_millis(50);
/// How long a sequence may take that can't be keys.
const SPLIT_WAIT: Duration = Duration::from_secs(1);

/// Cuts the bytes a terminal sends into events, however they were split on the way.
#[derive(Debug)]
pub struct InputParser {
    buffer: Vec<u8>,
    paste: Option<Paste>,
    escape_wait: Duration,
    deadline: Option<Instant>,
    /// Whether the kitty keyboard protocol was turned on.
    pub kitty: bool,
}

#[derive(Debug, Default)]
struct Paste {
    content: Vec<u8>,
    too_long: bool,
}

impl InputParser {
    /// `remote` allows for sequences that arrive slowly, as over SSH.
    pub fn new(remote: bool) -> Self {
        let escape_wait = if remote { ESCAPE_WAIT_REMOTE } else { ESCAPE_WAIT };
        Self { buffer: Vec::new(), paste: None, escape_wait, deadline: None, kitty: false }
    }

    /// When [`tick`](Self::tick) has to be called if nothing else arrives.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn feed(&mut self, data: &[u8], now: Instant) -> Vec<Event> {
        // Old terminals send Alt as the eighth bit.
        if let [byte @ 0x80..=0xff] = data
            && self.paste.is_none()
            && !(byte & 0xc0 == 0x80 && self.buffer.first().is_some_and(|first| *first >= 0xc0))
            && utf8_length(*byte) == 1
        {
            self.buffer.extend([0x1b, byte & 0x7f]);
        } else {
            self.buffer.extend_from_slice(data);
        }
        let mut events = Vec::new();
        self.process(&mut events);
        self.set_deadline(now);
        events
    }

    /// Settles sequences that never got complete.
    pub fn tick(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        if self.deadline.is_none_or(|deadline| now < deadline) {
            return events;
        }
        if self.buffer == b"\x1b" {
            self.buffer.clear();
            self.emit(b"\x1b", &mut events);
        } else if self.is_split_sequence() {
            self.buffer.clear();
        } else if self.buffer.first() == Some(&0x1b) {
            let key: Vec<u8> = self.buffer.drain(..self.buffer.len().min(2)).collect();
            self.emit(&key, &mut events);
            self.process(&mut events);
        } else {
            self.buffer.clear();
        }
        self.set_deadline(now);
        events
    }

    fn is_split_sequence(&self) -> bool {
        matches!(self.buffer.as_slice(), [0x1b, b'[', 0x30..=0x3f, ..])
    }

    fn set_deadline(&mut self, now: Instant) {
        let wait = if self.paste.is_some() || self.buffer.is_empty() {
            None
        } else if self.buffer == b"\x1b" {
            Some(self.escape_wait)
        } else if self.is_split_sequence() || self.buffer[0] != 0x1b {
            Some(SPLIT_WAIT)
        } else {
            Some(PENDING_WAIT)
        };
        self.deadline = wait.map(|wait| now + wait);
    }

    fn emit(&self, sequence: &[u8], events: &mut Vec<Event>) {
        if let Ok(sequence) = std::str::from_utf8(sequence) {
            events.extend(parse(sequence, self.kitty));
        }
    }

    fn process(&mut self, events: &mut Vec<Event>) {
        loop {
            if self.paste.is_some() {
                if !self.read_paste(events) {
                    return;
                }
            } else if self.buffer.starts_with(PASTE_START) {
                self.buffer.drain(..PASTE_START.len());
                self.paste = Some(Paste::default());
            } else {
                let Some(length) = self.next_sequence() else {
                    if self.buffer.len() > MAX_PENDING {
                        self.buffer.clear();
                    }
                    return;
                };
                let sequence: Vec<u8> = self.buffer.drain(..length).collect();
                self.emit(&sequence, events);
            }
        }
    }

    /// Takes what belongs to the paste; false when more has to arrive.
    fn read_paste(&mut self, events: &mut Vec<Event>) -> bool {
        let Some(paste) = &mut self.paste else { return true };
        let end = find(&self.buffer, PASTE_END);
        // The end marker itself may be cut in two.
        let held = (1..PASTE_END.len()).rev().find(|length| self.buffer.ends_with(&PASTE_END[..*length])).unwrap_or(0);
        let length = end.unwrap_or(self.buffer.len() - held);
        if !paste.too_long {
            paste.content.extend_from_slice(&self.buffer[..length]);
        }
        self.buffer.drain(..length);
        if paste.content.len() > MAX_PASTE {
            *paste = Paste { content: Vec::new(), too_long: true };
        }
        if end.is_none() {
            return false;
        }
        self.buffer.drain(..PASTE_END.len());
        let paste = self.paste.take().unwrap_or_default();
        events.push(Event::Paste(if paste.too_long {
            "[paste exceeded 16 MiB limit]".into()
        } else {
            String::from_utf8_lossy(&paste.content).into_owned()
        }));
        true
    }

    /// The length of the first complete sequence.
    fn next_sequence(&self) -> Option<usize> {
        let buffer = self.buffer.as_slice();
        let length = match buffer {
            [] | [0x1b] | [0x1b, 0x1b] => return None,
            [0x1b, 0x1b, b'[' | b'O', ..] => 1,
            [0x1b, 0x1b, ..] => 2,
            [0x1b, b'[', ..] => return csi_length(buffer),
            [0x1b, b'O', ..] => 3,
            [0x1b, b']' | b'_' | b'P', ..] => {
                let bell = buffer[1] != b'P';
                return (2..buffer.len()).find_map(|index| match &buffer[index..] {
                    [0x07, ..] if bell => Some(index + 1),
                    [0x1b, b'\\', ..] => Some(index + 2),
                    _ => None,
                });
            }
            [0x1b, second, ..] => 1 + utf8_length(*second),
            [first, ..] => utf8_length(*first),
        };
        (buffer.len() >= length).then_some(length)
    }
}

fn csi_length(buffer: &[u8]) -> Option<usize> {
    if buffer.get(2) == Some(&b'M') {
        return (buffer.len() >= 6).then_some(6);
    }
    let start = if buffer.get(2) == Some(&b'[') { 3 } else { 2 };
    for (index, byte) in buffer.iter().enumerate().skip(start) {
        let ends = match byte {
            0x40..=0x7e => true,
            b'$' => index > 2 && buffer[2..index].iter().all(u8::is_ascii_digit),
            // Broken off: what came so far was the Esc key, or nothing if it can't have been typed.
            0x20..=0x3f => false,
            _ => return Some(if matches!(buffer[2], 0x30..=0x3f) { index } else { 1 }),
        };
        if ends {
            return Some(index + 1);
        }
    }
    None
}

fn utf8_length(first: u8) -> usize {
    match first {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::super::{MouseButton, MouseKind, Reply};
    use super::*;
    use crate::color::Color;

    fn names(events: Vec<Event>) -> Vec<String> {
        events
            .into_iter()
            .map(|event| match event {
                Event::Key(key) => key.chord().to_string(),
                Event::Paste(text) => format!("paste {text:?}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// Feeds `parts` one after the other without waiting.
    fn feed(parts: &[&[u8]]) -> Vec<String> {
        let mut parser = InputParser::new(false);
        let now = Instant::now();
        parts.iter().flat_map(|part| names(parser.feed(part, now))).collect()
    }

    #[test]
    fn splits_what_arrives_together_and_joins_what_was_split() {
        assert_eq!(feed(&[b"ab\x1b[A\x1b[1;5Cc"]), ["A", "B", "↑", "Ctrl+→", "C"]);
        assert_eq!(feed(&[b"\x1b", b"[", b"1;", b"5C"]), ["Ctrl+→"]);
        assert_eq!(feed(&["é日".as_bytes()]), ["É", "日"]);
        assert_eq!(feed(&[b"\xc3", b"\xa9"]), ["É"]);
        assert_eq!(feed(&[b"\x1b\xc3\xa9"]), ["Alt+É"]);
        assert_eq!(feed(&[b"\x1b\x1b[A"]), ["Esc", "↑"]);
        assert_eq!(feed(&[b"\x1b[3$x\x1b[[Ay"]), ["Shift+Delete", "X", "F1", "Y"]);
        assert_eq!(feed(&[b"\xe1"]), Vec::<String>::new());
        assert_eq!(feed(&[b"\x81"]), ["Ctrl+Alt+A"]);
    }

    #[test]
    fn replies_and_unknown_sequences_type_nothing() {
        assert_eq!(feed(&[b"\x1b[?62;4ca"]), ["A"]);
        assert_eq!(feed(&[b"\x1b_Gi=1;OK\x1b\\a"]), ["A"]);
        assert_eq!(feed(&[b"\x1bP1+r\x1b\\a"]), ["A"]);
        assert_eq!(feed(&[b"\x1b[M !!a"]), ["A"]);
        assert_eq!(feed(&[b"\x1b[12\x1b[A"]), ["↑"]);
        let mut parser = InputParser::new(false);
        let now = Instant::now();
        assert_eq!(parser.feed(b"\x1b[?1u", now), [Event::Reply(Reply::Keyboard)]);
        assert_eq!(
            parser.feed(b"\x1b]11;rgb:1e1e/20/ffff\x1b\\", now),
            [Event::Reply(Reply::Background(Color::Rgb(0x1e, 0x20, 0xff)))]
        );
        assert_eq!(parser.feed(b"\x1b[I\x1b[O", now), [Event::Active(true), Event::Active(false)]);
    }

    #[test]
    fn a_lone_escape_waits_for_a_moment() {
        let mut parser = InputParser::new(false);
        let now = Instant::now();
        assert!(parser.feed(b"\x1b", now).is_empty());
        assert_eq!(parser.deadline(), Some(now + ESCAPE_WAIT));
        assert!(parser.tick(now + Duration::from_millis(5)).is_empty());
        assert_eq!(names(parser.tick(now + ESCAPE_WAIT)), ["Esc"]);
        assert_eq!(parser.deadline(), None);
    }

    #[test]
    fn unfinished_sequences_become_keys_or_disappear() {
        let mut parser = InputParser::new(false);
        let now = Instant::now();
        assert!(parser.feed(b"\x1b[", now).is_empty());
        assert_eq!(names(parser.tick(now + PENDING_WAIT)), ["Alt+["]);
        assert!(parser.feed(b"\x1b[1;", now).is_empty());
        assert!(parser.tick(now + PENDING_WAIT).is_empty());
        assert!(parser.tick(now + SPLIT_WAIT).is_empty());
        assert_eq!(names(parser.feed(b"a", now)), ["A"]);
        assert!(parser.feed(b"\x1b]xy", now).is_empty());
        assert_eq!(names(parser.tick(now + PENDING_WAIT)), ["Alt+]", "X", "Y"]);
    }

    #[test]
    fn pastes_arrive_whole() {
        assert_eq!(feed(&[b"\x1b[200~a\x1b[A\nb\x1b[201~c"]), ["paste \"a\\u{1b}[A\\nb\"", "C"]);
        assert_eq!(feed(&[b"\x1b[200~hel", b"lo\x1b[2", b"01~"]), ["paste \"hello\""]);
        assert_eq!(feed(&[b"\x1b[20", b"0~x\x1b", b"y\x1b[201~"]), ["paste \"x\\u{1b}y\""]);
        assert_eq!(feed(&[b"\x1b[200~\xe9\x1b[201~"]), ["paste \"\u{fffd}\""]);
    }

    #[test]
    fn huge_pastes_are_refused() {
        let mut parser = InputParser::new(false);
        let now = Instant::now();
        parser.feed(PASTE_START, now);
        for _ in 0..17 {
            assert!(parser.feed(&vec![b'x'; 1024 * 1024], now).is_empty());
        }
        assert_eq!(names(parser.feed(PASTE_END, now)), ["paste \"[paste exceeded 16 MiB limit]\""]);
        assert_eq!(names(parser.feed(b"a", now)), ["A"]);
    }

    #[test]
    fn reads_the_mouse() {
        let mut parser = InputParser::new(false);
        let mut mouse = |data: &str| match parser.feed(data.as_bytes(), Instant::now()).as_slice() {
            [Event::Mouse(mouse)] => (mouse.kind, mouse.row, mouse.column),
            other => panic!("{other:?}"),
        };
        assert_eq!(mouse("\x1b[<0;5;3M"), (MouseKind::Press(MouseButton::Left), 2, 4));
        assert_eq!(mouse("\x1b[<2;1;1m"), (MouseKind::Release(MouseButton::Right), 0, 0));
        assert_eq!(mouse("\x1b[<64;1;1M"), (MouseKind::WheelUp, 0, 0));
        assert_eq!(mouse("\x1b[<69;1;1M"), (MouseKind::WheelDown, 0, 0));
        assert_eq!(mouse("\x1b[<32;9;1M"), (MouseKind::Drag(MouseButton::Left), 0, 8));
        assert_eq!(mouse("\x1b[<35;9;1M"), (MouseKind::Move, 0, 8));
    }
}
