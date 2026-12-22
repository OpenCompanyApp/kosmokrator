//! Splits text into plain runs and terminal control sequences.

use crate::color::Color;
use crate::text::{Attr, TextStyle};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    Text(&'a str),
    Control(char),
    Csi {
        params: &'a str,
        intermediates: &'a str,
        last: char,
    },
    /// The content of an operating system command, without its terminator.
    Osc(&'a str),
    /// A sequence without meaning here, or a broken one.
    Other,
}

pub(crate) struct Tokens<'a> {
    rest: &'a str,
}

pub(crate) fn tokens(text: &str) -> Tokens<'_> {
    Tokens { rest: text }
}

impl<'a> Tokens<'a> {
    fn take(&mut self, bytes: usize) -> &'a str {
        let (head, tail) = self.rest.split_at(bytes);
        self.rest = tail;
        head
    }

    fn csi(&mut self) -> Token<'a> {
        let bytes = self.rest.as_bytes();
        let params = bytes.iter().take_while(|byte| (0x30..=0x3f).contains(*byte)).count();
        let intermediates = bytes[params..].iter().take_while(|byte| (0x20..=0x2f).contains(*byte)).count();
        let params = self.take(params);
        let intermediates = self.take(intermediates);
        match self.rest.as_bytes().first() {
            Some(byte @ 0x40..=0x7e) => {
                self.take(1);
                Token::Csi { params, intermediates, last: char::from(*byte) }
            }
            _ => Token::Other,
        }
    }

    /// Reads up to the string's terminator. A line break ends a string that was never closed, so that a stray
    /// introducer can't swallow everything after it.
    fn string(&mut self) -> &'a str {
        let end = self.rest.find(['\x07', '\x1b', '\n', '\r', '\u{9c}']).unwrap_or(self.rest.len());
        let content = self.take(end);
        if self.rest.starts_with("\x1b\\") {
            self.take(2);
        } else if self.rest.starts_with('\x07') {
            self.take(1);
        } else if self.rest.starts_with('\u{9c}') {
            self.take(2);
        }
        content
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        let first = self.rest.chars().next()?;
        if !first.is_control() {
            let end = self.rest.find(char::is_control).unwrap_or(self.rest.len());
            return Some(Token::Text(self.take(end)));
        }
        self.take(first.len_utf8());
        if first != '\x1b' {
            return Some(Token::Control(first));
        }
        let Some(kind) = self.rest.chars().next() else { return Some(Token::Other) };
        Some(match kind {
            '[' => {
                self.take(1);
                self.csi()
            }
            ']' => {
                self.take(1);
                Token::Osc(self.string())
            }
            'P' | '_' | '^' | 'X' => {
                self.take(1);
                self.string();
                Token::Other
            }
            ' '..='/' => {
                let intermediates = self.rest.bytes().take_while(|byte| (0x20..=0x2f).contains(byte)).count();
                self.take(intermediates);
                if self.rest.bytes().next().is_some_and(|byte| (0x30..=0x7e).contains(&byte)) {
                    self.take(1);
                }
                Token::Other
            }
            '0'..='~' => {
                self.take(1);
                Token::Other
            }
            _ => Token::Other,
        })
    }
}

/// Applies the parameters of an SGR sequence (`CSI … m`) to `style`.
pub(crate) fn apply_sgr(style: &mut TextStyle, params: &str) {
    let mut codes = params.split(';');
    while let Some(code) = codes.next() {
        let mut parts = code.split(':');
        let number: u16 = match parts.next() {
            None | Some("") => 0,
            Some(text) => text.parse().unwrap_or(u16::MAX),
        };
        match number {
            0 => {
                let link = style.link.take();
                *style = TextStyle::default();
                style.link = link;
            }
            1 => style.set(Attr::Bold, Some(true)),
            2 => style.set(Attr::Dim, Some(true)),
            3 => style.set(Attr::Italic, Some(true)),
            4 => style.set(Attr::Underline, if parts.next() == Some("0") { None } else { Some(true) }),
            7 => style.set(Attr::Reverse, Some(true)),
            9 => style.set(Attr::Strike, Some(true)),
            21 => style.set(Attr::Underline, Some(true)),
            22 => {
                style.set(Attr::Bold, None);
                style.set(Attr::Dim, None);
            }
            23 => style.set(Attr::Italic, None),
            24 => style.set(Attr::Underline, None),
            27 => style.set(Attr::Reverse, None),
            29 => style.set(Attr::Strike, None),
            30..=37 => style.fg = Some(Color::Ansi((number - 30) as u8)),
            90..=97 => style.fg = Some(Color::Ansi((number - 90 + 8) as u8)),
            40..=47 => style.bg = Some(Color::Ansi((number - 40) as u8)),
            100..=107 => style.bg = Some(Color::Ansi((number - 100 + 8) as u8)),
            39 => style.fg = None,
            49 => style.bg = None,
            38 | 48 => {
                let color = if code.contains(':') { colon_color(parts) } else { extended_color(&mut codes) };
                if let Some(color) = color {
                    *(if number == 38 { &mut style.fg } else { &mut style.bg }) = Some(color);
                }
            }
            _ => {}
        }
    }
}

fn extended_color<'a>(parts: &mut impl Iterator<Item = &'a str>) -> Option<Color> {
    let mut byte = || parts.next().map(|text| text.parse::<u8>().unwrap_or(0));
    match byte()? {
        5 => byte().map(Color::Palette),
        2 => Some(Color::Rgb(byte()?, byte()?, byte()?)),
        _ => None,
    }
}

/// `38:2:<space>:r:g:b`, where the colour space may be left out.
fn colon_color<'a>(parts: impl Iterator<Item = &'a str>) -> Option<Color> {
    let parts: Vec<&str> = parts.collect();
    match parts.as_slice() {
        ["2", _, r, g, b, ..] => extended_color(&mut ["2", *r, *g, *b].into_iter()),
        _ => extended_color(&mut parts.into_iter()),
    }
}

/// The address in a hyperlink command (`OSC 8`): `Some(None)` closes the link.
pub(crate) fn hyperlink(osc: &str) -> Option<Option<&str>> {
    let (_, address) = osc.strip_prefix("8;")?.split_once(';')?;
    Some(Some(address).filter(|address| !address.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_text_and_sequences() {
        let found: Vec<Token> = tokens("a\x1b[1;31mb\x1b]8;;https://x.org\x07c\x1b(B\x1b7\x08").collect();
        assert_eq!(
            found,
            [
                Token::Text("a"),
                Token::Csi { params: "1;31", intermediates: "", last: 'm' },
                Token::Text("b"),
                Token::Osc("8;;https://x.org"),
                Token::Text("c"),
                Token::Other,
                Token::Other,
                Token::Control('\x08'),
            ]
        );
    }

    #[test]
    fn broken_sequences_never_hide_the_text_after_them() {
        for (text, visible) in [
            ("\x1b[12é", "é"),
            ("\x1b]0;title\nnext", "next"),
            ("\x1bPdata\x1b\\ok", "ok"),
            ("\x1b", ""),
            ("\x1b[", ""),
            ("\u{9b}31mred", "31mred"),
        ] {
            let plain: String = tokens(text)
                .filter_map(|token| if let Token::Text(text) = token { Some(text) } else { None })
                .collect();
            assert_eq!(plain, visible, "{text:?}");
        }
    }

    #[test]
    fn reads_every_colour_form() {
        let style = |params: &str| {
            let mut style = TextStyle::default();
            apply_sgr(&mut style, params);
            style
        };
        assert_eq!(style("38;5;214").fg, Some(Color::Palette(214)));
        assert_eq!(style("48;2;1;2;3").bg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(style("38:2::1:2:3").fg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(style("38:2:1:2:3").fg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(style("38:5:9").fg, Some(Color::Palette(9)));
        assert_eq!(style("97;104").fg, Some(Color::Ansi(15)));
        assert!(style("1;4:3").is(Attr::Bold) && style("1;4:3").is(Attr::Underline));
        assert_eq!(style("1;4;31;0"), TextStyle::default());
        assert_eq!(style("1;"), TextStyle::default());
    }
}
