//! A grid of characters to draw pictures on.

use std::f32::consts::TAU;

use kosmo_tui::{Color, Line, Span, TextStyle, width};

pub type Rgb = (u8, u8, u8);

pub struct Canvas {
    pub columns: i32,
    pub rows: i32,
    cells: Vec<Option<(char, Rgb)>>,
}

impl Canvas {
    pub fn new(columns: usize, rows: usize) -> Self {
        Self { columns: columns as i32, rows: rows as i32, cells: vec![None; columns * rows] }
    }

    pub fn put(&mut self, row: i32, column: i32, char: char, color: Rgb) {
        if (0..self.rows).contains(&row) && (0..self.columns).contains(&column) {
            self.cells[(row * self.columns + column) as usize] = (char != ' ').then_some((char, color));
        }
    }

    /// Writes text; its spaces leave what is there.
    pub fn text(&mut self, row: i32, mut column: i32, text: &str, color: Rgb) {
        for char in text.chars() {
            if char != ' ' {
                self.put(row, column, char, color);
            }
            column += width(char.encode_utf8(&mut [0; 4])) as i32;
        }
    }

    pub fn centered(&mut self, row: i32, text: &str, color: Rgb) {
        self.text(row, (self.columns - width(text) as i32) / 2, text, color);
    }

    /// Draws around a middle, twice as wide as high because that is how characters are.
    pub fn round(&mut self, (row, column): (i32, i32), radius: f32, turn: f32, char: char, color: Rgb) {
        let angle = turn * TAU;
        self.put(
            row - (radius * angle.sin()).round() as i32,
            column + (radius * angle.cos() * 2.0).round() as i32,
            char,
            color,
        );
    }

    pub fn lines(&self) -> Vec<Line> {
        self.cells
            .chunks(self.columns.max(1) as usize)
            .map(|row| {
                let mut line = Line::new();
                let mut skip = false;
                let last = row.iter().rposition(Option::is_some).map_or(0, |last| last + 1);
                for (at, cell) in row[..last].iter().enumerate() {
                    if std::mem::take(&mut skip) {
                        continue;
                    }
                    let Some((char, (r, g, b))) = cell else {
                        line.push(Span::plain(" "));
                        continue;
                    };
                    let text = char.to_string();
                    skip = width(&text) == 2;
                    // Half of a wide character at the edge would push everything over it.
                    let text = if skip && at + 1 == row.len() { " ".to_owned() } else { text };
                    line.push(Span::new(text, TextStyle::new().fg(Color::Rgb(*r, *g, *b))));
                }
                line
            })
            .collect()
    }
}

/// A number from 0 to 1 that is always the same for the same place.
pub fn chance(a: i32, b: i32) -> f32 {
    let mut hash = (a as u32).wrapping_mul(0x9e37_79b1) ^ (b as u32).wrapping_mul(0x85eb_ca77);
    hash = (hash ^ (hash >> 15)).wrapping_mul(0x2c1b_3c6d);
    hash = (hash ^ (hash >> 12)).wrapping_mul(0x297a_2d39);
    (hash ^ (hash >> 15)) as f32 / u32::MAX as f32
}

pub fn shade((r, g, b): Rgb, light: f32) -> Rgb {
    let scale = |value: u8| (f32::from(value) * light.clamp(0.0, 1.0)) as u8;
    (scale(r), scale(g), scale(b))
}

pub fn mix(from: Rgb, to: Rgb, amount: f32) -> Rgb {
    let amount = amount.clamp(0.0, 1.0);
    let between = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount) as u8;
    (between(from.0, to.0), between(from.1, to.1), between(from.2, to.2))
}

pub fn pick<T: Copy>(items: &[T], chance: f32) -> T {
    items[((chance * items.len() as f32) as usize).min(items.len() - 1)]
}

const STARS: [char; 7] = ['·', '∙', '⋆', '˙', '✦', '⊹', '·'];

/// Stars that twinkle, over the first part of the canvas that `reach` says.
pub fn stars(canvas: &mut Canvas, share: f32, seconds: f32, reach: f32) {
    for row in 0..canvas.rows {
        for column in 0..canvas.columns {
            if chance(row, column) > share || chance(column, row + 7) > reach {
                continue;
            }
            let own = chance(row + 31, column);
            let light = 0.35 + 0.3 * own + 0.25 * (seconds * (0.6 + own) * TAU / 3.0 + own * TAU).sin();
            let color = shade((200, 200, 230), light);
            canvas.put(row, column, pick(&STARS, chance(row, column + 13)), color);
        }
    }
}

pub const LOGO: [&str; 6] = [
    "██╗  ██╗ ██████╗ ███████╗███╗   ███╗ ██████╗ ██╗  ██╗██████╗  █████╗ ████████╗ ██████╗ ██████╗ ",
    "██║ ██╔╝██╔═══██╗██╔════╝████╗ ████║██╔═══██╗██║ ██╔╝██╔══██╗██╔══██╗╚══██╔══╝██╔═══██╗██╔══██╗",
    "█████╔╝ ██║   ██║███████╗██╔████╔██║██║   ██║█████╔╝ ██████╔╝███████║   ██║   ██║   ██║██████╔╝",
    "██╔═██╗ ██║   ██║╚════██║██║╚██╔╝██║██║   ██║██╔═██╗ ██╔══██╗██╔══██║   ██║   ██║   ██║██╔══██╗",
    "██║  ██╗╚██████╔╝███████║██║ ╚═╝ ██║╚██████╔╝██║  ██╗██║  ██║██║  ██║   ██║   ╚██████╔╝██║  ██║",
    "╚═╝  ╚═╝ ╚═════╝ ╚══════╝╚═╝     ╚═╝ ╚═════╝ ╚═╝  ╚═╝╚═╝  ╚═╝╚═╝  ╚═╝   ╚═╝    ╚═════╝ ╚═╝  ╚═╝",
];
pub const LOGO_COLUMNS: i32 = 95;
const FIRE: [Rgb; 6] = [(180, 20, 20), (220, 40, 30), (255, 60, 40), (255, 80, 50), (220, 40, 30), (160, 20, 20)];

/// The name in big letters, as far as `done` says, with a glowing edge.
pub fn logo(canvas: &mut Canvas, top: i32, done: f32) {
    let left = (canvas.columns - LOGO_COLUMNS) / 2;
    let edge = done * (LOGO_COLUMNS + 12) as f32;
    for (row, (text, color)) in LOGO.iter().zip(FIRE).enumerate() {
        // Slanted, so that it runs through the letters like a flame.
        let edge = edge - row as f32;
        for (column, char) in text.chars().enumerate().filter(|(column, char)| *char != ' ' && (*column as f32) < edge)
        {
            let heat = 1.0 - (edge - column as f32) / 10.0;
            canvas.put(top + row as i32, left + column as i32, char, mix(color, (255, 230, 160), heat));
        }
    }
}

pub const PLANETS: [(char, Rgb); 8] = [
    ('☿', (180, 180, 200)),
    ('♀', (255, 180, 100)),
    ('♁', (80, 160, 255)),
    ('♂', (255, 80, 60)),
    ('♃', (255, 200, 130)),
    ('♄', (210, 180, 140)),
    ('♅', (130, 210, 230)),
    ('♆', (70, 100, 220)),
];
