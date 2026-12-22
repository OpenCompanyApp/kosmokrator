//! What a new session starts with: the name between the stars.

use std::time::{Duration, Instant};

use kosmo_tui::{Line, RenderCx, Span, Widget};

use super::{
    Msg,
    canvas::{Canvas, LOGO_COLUMNS, PLANETS, logo, mix, shade, stars},
};

const STEP: Duration = Duration::from_millis(50);
const LENGTH: f32 = 1.8;
const TITLE: &str = "Κοσμοκράτωρ — Ruler of the Cosmos";

pub struct Banner {
    began: Option<Instant>,
    big: bool,
    light: bool,
    /// What it is and where it works.
    facts: String,
}

impl Banner {
    pub fn new(big: bool, light: bool, facts: String) -> Self {
        Self { began: None, big, light, facts }
    }

    pub fn set_light(&mut self, light: bool) {
        self.light = light;
    }
}

impl Widget<Msg> for Banner {
    fn kind(&self) -> &'static str {
        "banner"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let columns = cx.columns();
        let mut facts = Line::styled(&self.facts, cx.part("dim")).truncate(columns, "…");
        let center = |line: Line| {
            let mut centered = Line::blank(columns.saturating_sub(line.width()) / 2);
            centered.append(line);
            centered
        };
        if !self.big || (columns as i32) < LOGO_COLUMNS + 4 || cx.rows() < 20 {
            let mut name = Line::styled("⚡ ", cx.part("gold"));
            name.push(Span::new("KosmoKrator", cx.part("fire")));
            name = if columns >= 60 {
                name.push(Span::new(format!("  {TITLE}"), cx.part("gold")));
                center(name)
            } else {
                name
            };
            if columns >= 60 {
                facts = center(facts);
            }
            return vec![Line::new(), name, facts];
        }

        let now = cx.now();
        let began = *self.began.get_or_insert(now);
        let seconds = if cx.motion() { now.duration_since(began).as_secs_f32() } else { LENGTH };
        if seconds < LENGTH {
            cx.frame(began, STEP);
        }
        let done = (seconds / LENGTH).min(1.0);
        let part = |from: f32, to: f32| ((done - from) / (to - from)).clamp(0.0, 1.0);
        let mut canvas = Canvas::new(columns, 13);
        // On a light background stars are only dirt.
        if !self.light {
            stars(&mut canvas, 0.03, seconds.min(LENGTH), part(0.0, 0.4));
        }
        for row in 2..8 {
            for column in (canvas.columns - LOGO_COLUMNS) / 2 - 2..(canvas.columns + LOGO_COLUMNS) / 2 + 2 {
                canvas.put(row, column, ' ', (0, 0, 0));
            }
        }
        for row in [9, 11] {
            for column in canvas.columns / 2 - 21..canvas.columns / 2 + 22 {
                canvas.put(row, column, ' ', (0, 0, 0));
            }
        }
        logo(&mut canvas, 2, part(0.1, 0.75));
        let ground = if self.light { (250, 250, 250) } else { (20, 20, 24) };
        let gold = if self.light { (138, 90, 0) } else { (255, 200, 80) };
        if part(0.5, 0.9) > 0.0 {
            canvas.centered(9, &format!("⚡ {TITLE} ⚡"), mix(ground, gold, part(0.5, 0.9)));
        }
        let shown = (part(0.6, 1.0) * PLANETS.len() as f32) as usize;
        let left = canvas.columns / 2 - 14;
        for (index, (sign, color)) in PLANETS.into_iter().enumerate().take(shown) {
            canvas.put(11, left + index as i32 * 4, sign, if self.light { shade(color, 0.7) } else { color });
        }
        let mut lines = canvas.lines();
        lines.push(center(facts));
        lines
    }
}
