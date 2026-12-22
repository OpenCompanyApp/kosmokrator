use std::fmt::Write;

/// A colour as the terminal is asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    /// The terminal's own foreground or background.
    Default,
    /// One of the sixteen colours of the user's theme.
    Ansi(u8),
    /// The 256-colour palette.
    Palette(u8),
    Rgb(u8, u8, u8),
}

/// How many colours the terminal can show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColorDepth {
    None,
    Ansi,
    Palette,
    #[default]
    True,
}

impl ColorDepth {
    /// Reads `NO_COLOR`, `COLORTERM` and `TERM` through `var`.
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name: &str| var(name).filter(|value| !value.is_empty());
        let term = set("TERM").unwrap_or_default();
        if set("NO_COLOR").is_some() || term == "dumb" {
            return Self::None;
        }
        let truecolor = set("COLORTERM").is_some_and(|value| value == "truecolor" || value == "24bit");
        if truecolor || ["kitty", "ghostty", "direct", "alacritty", "wezterm"].iter().any(|name| term.contains(name)) {
            Self::True
        } else if term.contains("256color") {
            Self::Palette
        } else {
            Self::Ansi
        }
    }
}

/// The names and usual values of the sixteen theme colours.
const NAMED: [(&str, (u8, u8, u8)); 16] = [
    ("black", (0, 0, 0)),
    ("red", (205, 0, 0)),
    ("green", (0, 205, 0)),
    ("yellow", (205, 205, 0)),
    ("blue", (0, 0, 238)),
    ("magenta", (205, 0, 205)),
    ("cyan", (0, 205, 205)),
    ("white", (229, 229, 229)),
    ("bright_black", (127, 127, 127)),
    ("bright_red", (255, 0, 0)),
    ("bright_green", (0, 255, 0)),
    ("bright_yellow", (255, 255, 0)),
    ("bright_blue", (92, 92, 255)),
    ("bright_magenta", (255, 0, 255)),
    ("bright_cyan", (0, 255, 255)),
    ("bright_white", (255, 255, 255)),
];

const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

impl Color {
    pub const BLACK: Self = Self::Ansi(0);
    pub const RED: Self = Self::Ansi(1);
    pub const GREEN: Self = Self::Ansi(2);
    pub const YELLOW: Self = Self::Ansi(3);
    pub const BLUE: Self = Self::Ansi(4);
    pub const MAGENTA: Self = Self::Ansi(5);
    pub const CYAN: Self = Self::Ansi(6);
    pub const WHITE: Self = Self::Ansi(7);
    pub const GRAY: Self = Self::Ansi(8);

    /// A colour from `0xRRGGBB`.
    pub const fn hex(value: u32) -> Self {
        Self::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
    }

    /// Reads a name (`cyan`, `bright_red`), a palette number (`214`) or `#rgb` / `#rrggbb`.
    pub fn parse(text: &str) -> Option<Self> {
        if let Some(digits) = text.strip_prefix('#') {
            let long: String = match digits.len() {
                3 => digits.chars().flat_map(|digit| [digit, digit]).collect(),
                6 => digits.to_owned(),
                _ => return None,
            };
            if !long.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            return u32::from_str_radix(&long, 16).ok().map(Self::hex);
        }
        let name = text.to_ascii_lowercase();
        match name.as_str() {
            "default" => Some(Self::Default),
            "gray" | "grey" => Some(Self::GRAY),
            _ => match NAMED.iter().position(|(known, _)| *known == name) {
                Some(index) => Some(Self::Ansi(index as u8)),
                None => name.parse().ok().map(Self::Palette),
            },
        }
    }

    /// The colour's red, green and blue. Theme colours give their usual values.
    pub fn to_rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Default => NAMED[7].1,
            Self::Ansi(index) => NAMED[usize::from(index & 15)].1,
            Self::Palette(index @ 0..16) => NAMED[usize::from(index)].1,
            Self::Palette(index @ 16..232) => {
                let index = usize::from(index - 16);
                (CUBE[index / 36], CUBE[index % 36 / 6], CUBE[index % 6])
            }
            Self::Palette(index) => {
                let level = 8 + 10 * (index - 232);
                (level, level, level)
            }
            Self::Rgb(r, g, b) => (r, g, b),
        }
    }

    /// Moves `amount` (0 to 1) of the way towards `other`.
    pub fn mix(self, other: Self, amount: f32) -> Self {
        let amount = amount.clamp(0.0, 1.0);
        let (from, to) = (self.to_rgb(), other.to_rgb());
        let blend = |a: u8, b: u8| (f32::from(a) * (1.0 - amount) + f32::from(b) * amount).round() as u8;
        Self::Rgb(blend(from.0, to.0), blend(from.1, to.1), blend(from.2, to.2))
    }

    /// The nearest colour the terminal can show, or none.
    pub fn at(self, depth: ColorDepth) -> Option<Self> {
        match (depth, self) {
            (ColorDepth::None, _) => None,
            (ColorDepth::True, _) | (_, Self::Default | Self::Ansi(_)) => Some(self),
            (ColorDepth::Palette, Self::Palette(_)) => Some(self),
            (ColorDepth::Palette, Self::Rgb(r, g, b)) => Some(Self::Palette(nearest_palette((r, g, b)))),
            (ColorDepth::Ansi, _) => {
                let rgb = self.to_rgb();
                let nearest = (0..16u8).min_by_key(|index| distance(rgb, NAMED[usize::from(*index)].1));
                nearest.map(Self::Ansi)
            }
        }
    }

    /// Adds the colour's SGR parameters, each preceded by `;`.
    pub(crate) fn write_sgr(self, background: bool, out: &mut String) {
        let shift = if background { 10 } else { 0 };
        let _ = match self {
            Self::Default => write!(out, ";{}", 39 + shift),
            Self::Ansi(index @ 0..8) => write!(out, ";{}", 30 + shift + u16::from(index)),
            Self::Ansi(index) => write!(out, ";{}", 90 + shift + u16::from((index - 8) & 7)),
            Self::Palette(index) => write!(out, ";{};5;{index}", 38 + shift),
            Self::Rgb(r, g, b) => write!(out, ";{};2;{r};{g};{b}", 38 + shift),
        };
    }
}

fn distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let square = |x: u8, y: u8| u32::from(x.abs_diff(y)).pow(2);
    // Eyes are most sensitive to green, least to blue.
    3 * square(a.0, b.0) + 6 * square(a.1, b.1) + square(a.2, b.2)
}

fn nearest_palette(rgb: (u8, u8, u8)) -> u8 {
    let step = |value: u8| (0..6usize).min_by_key(|index| CUBE[*index].abs_diff(value)).unwrap_or(0);
    let (r, g, b) = (step(rgb.0), step(rgb.1), step(rgb.2));
    let cube = 16 + 36 * r + 6 * g + b;
    let average = (u16::from(rgb.0) + u16::from(rgb.1) + u16::from(rgb.2)) / 3;
    let gray = 232 + (average.saturating_sub(3) / 10).min(23) as u8;
    let cube = cube as u8;
    if distance(rgb, Color::Palette(gray).to_rgb()) < distance(rgb, Color::Palette(cube).to_rgb()) {
        gray
    } else {
        cube
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_names_numbers_and_hex() {
        assert_eq!(Color::parse("Cyan"), Some(Color::CYAN));
        assert_eq!(Color::parse("grey"), Some(Color::Ansi(8)));
        assert_eq!(Color::parse("214"), Some(Color::Palette(214)));
        assert_eq!(Color::parse("#f80"), Some(Color::Rgb(255, 136, 0)));
        assert_eq!(Color::parse("#ff8800"), Some(Color::hex(0xff8800)));
        for bad in ["", "#ff", "#gggggg", "256", "cyanish", "#+12345"] {
            assert_eq!(Color::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn mixes_and_reduces() {
        assert_eq!(Color::hex(0x000000).mix(Color::hex(0xffffff), 0.5), Color::Rgb(128, 128, 128));
        assert_eq!(Color::hex(0xff0000).at(ColorDepth::Palette), Some(Color::Palette(196)));
        assert_eq!(Color::hex(0x808080).at(ColorDepth::Palette), Some(Color::Palette(244)));
        assert_eq!(Color::hex(0xff1010).at(ColorDepth::Ansi), Some(Color::Ansi(9)));
        assert_eq!(Color::RED.at(ColorDepth::Palette), Some(Color::RED));
        assert_eq!(Color::RED.at(ColorDepth::None), None);
    }

    #[test]
    fn detects_the_depth() {
        let depth = |pairs: &'static [(&str, &str)]| {
            ColorDepth::detect(move |name| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).into()))
        };
        assert_eq!(depth(&[("TERM", "xterm-256color")]), ColorDepth::Palette);
        assert_eq!(depth(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]), ColorDepth::True);
        assert_eq!(depth(&[("TERM", "xterm-kitty")]), ColorDepth::True);
        assert_eq!(depth(&[("TERM", "linux")]), ColorDepth::Ansi);
        assert_eq!(depth(&[("TERM", "xterm-kitty"), ("NO_COLOR", "1")]), ColorDepth::None);
    }
}
