//! How the cosmos came to be, in eight chapters. Any key ends it.

use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};

use kosmo_tui::{Event, EventCx, KeyKind, Line, MouseKind, RenderCx, Widget};

use super::{
    Msg,
    canvas::{Canvas, LOGO_COLUMNS, PLANETS, Rgb, chance, logo, mix, pick, shade, stars},
};

const STEP: Duration = Duration::from_millis(50);
/// Seconds that the title of a chapter shows, and then its picture.
const TITLE: f32 = 1.6;
const SCENE: f32 = 4.8;

struct Chapter {
    title: &'static str,
    line: &'static str,
    /// What is told below the picture.
    story: &'static str,
    color: Rgb,
    /// Draws the picture after some seconds.
    draw: fn(&mut Canvas, f32),
}

const CHAPTERS: [Chapter; 8] = [
    Chapter {
        title: "Ι  ΧΑΟΣ",
        line: "In the beginning, there was nothing.",
        story: "Chaos was first of all, a gaping void without form.",
        color: (120, 120, 140),
        draw: chaos,
    },
    Chapter {
        title: "ΙΙ  ΕΡΕΒΟΣ ΚΑΙ ΝΥΞ",
        line: "From the void came Darkness and Night.",
        story: "Erebos shrouded the abyss. Nyx veiled the heavens.",
        color: (130, 110, 170),
        draw: night,
    },
    Chapter {
        title: "ΙΙΙ  ΦΩΣ",
        line: "And then — Light.",
        story: "From the clash of Darkness and Void, Light was born.",
        color: (230, 200, 110),
        draw: light,
    },
    Chapter {
        title: "ΙV  ΓΑΙΑ",
        line: "The Earth took shape beneath the stars.",
        story: "Gaia, broad-breasted Earth, rose as the foundation of all things.",
        color: (100, 180, 100),
        draw: earth,
    },
    Chapter {
        title: "V  ΤΙΤΑΝΕΣ",
        line: "The ancient powers awakened.",
        story: "Twelve Titans, children of Gaia and Ouranos, strode across the young world.",
        color: (200, 175, 125),
        draw: titans,
    },
    Chapter {
        title: "VΙ  ΤΙΤΑΝΟΜΑΧΙΑ",
        line: "War shook the heavens.",
        story: "The heavens cracked. The old order fell.",
        color: (230, 110, 60),
        draw: war,
    },
    Chapter {
        title: "VΙΙ  ΚΟΣΜΟΚΡΑΤΩΡ",
        line: "From the ashes, a Ruler was forged.",
        story: "Κοσμοκράτωρ — Ruler of the Cosmos",
        color: (255, 200, 80),
        draw: ruler,
    },
    Chapter {
        title: "VΙΙΙ  Η ΤΑΞΗ",
        line: "The cosmos took its eternal shape.",
        story: "The planets found their orbits. The cosmos breathed.",
        color: (130, 170, 230),
        draw: order,
    },
];

#[derive(Default)]
pub struct Theogony {
    began: Option<Instant>,
}

impl Widget<Msg> for Theogony {
    fn kind(&self) -> &'static str {
        "theogony"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let now = cx.now();
        let began = *self.began.get_or_insert(now);
        let mut canvas = Canvas::new(cx.columns(), cx.rows());
        let rows = canvas.rows;
        let seconds = now.duration_since(began).as_secs_f32();
        // Without motion it stays at the end.
        let (index, time) = if cx.motion() {
            cx.wake_in(STEP);
            ((seconds / (TITLE + SCENE)) as usize, seconds % (TITLE + SCENE))
        } else {
            (CHAPTERS.len(), 0.0)
        };
        let (chapter, time) = match CHAPTERS.get(index) {
            Some(chapter) => (chapter, time),
            // The last picture goes on.
            None => (&CHAPTERS[CHAPTERS.len() - 1], TITLE + SCENE + seconds),
        };
        if time < TITLE {
            let light = (time / 0.4).min((TITLE - time) / 0.4);
            canvas.centered(rows / 2 - 1, chapter.title, shade(chapter.color, light));
            let half = (time * 40.0).min(24.0) as i32;
            for column in -half..=half {
                canvas.put(rows / 2, canvas.columns / 2 + column, '─', shade((90, 80, 100), light));
            }
            canvas.centered(rows / 2 + 1, chapter.line, shade((150, 150, 160), light));
        } else {
            let time = time - TITLE;
            (chapter.draw)(&mut canvas, time);
            for column in 0..canvas.columns {
                canvas.put(rows - 2, column, ' ', chapter.color);
            }
            let told: String = chapter.story.chars().take((time * 28.0) as usize).collect();
            let left = (canvas.columns - kosmo_tui::width(chapter.story) as i32) / 2;
            canvas.text(rows - 2, left, &told, chapter.color);
        }
        canvas.lines()
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        let ends = match event {
            Event::Key(key) => key.kind == KeyKind::Press,
            Event::Mouse(mouse) => matches!(mouse.kind, MouseKind::Press(_)),
            _ => false,
        };
        if ends {
            cx.emit(Msg::Back);
        }
        ends
    }

    fn focusable(&self) -> bool {
        true
    }
}

/// How far something is that begins and ends at these seconds, from 0 to 1.
fn during(time: f32, from: f32, to: f32) -> f32 {
    ((time - from) / (to - from)).clamp(0.0, 1.0)
}

fn middle(canvas: &Canvas) -> (i32, i32) {
    (canvas.rows / 2 - 1, canvas.columns / 2)
}

fn chaos(canvas: &mut Canvas, time: f32) {
    let center = middle(canvas);
    let widest = canvas.columns as f32 / 4.0;
    for index in 0..canvas.columns * canvas.rows / 14 {
        let (own, other) = (chance(index, 1), chance(index, 2));
        let pull = 1.0 - during(time, 3.2, SCENE).powi(2);
        let radius = (other * widest * 1.3 + (time * 2.0 + own * 9.0).sin()) * pull;
        let turn = own + time * (0.05 + 0.3 / (1.0 + radius));
        let color = shade((150, 150, 175), 0.2 + 0.7 * chance(index, 3) * during(time, 0.0, 0.8));
        canvas.round(center, radius, turn, pick(&['·', '∙', '°', '~', '∿', '⊹', '×'], chance(index, 4)), color);
    }
    let pulse = 0.5 + 0.5 * (time * 5.0).sin();
    canvas.put(center.0, center.1, if pulse > 0.5 { '◉' } else { '●' }, shade((200, 200, 230), 0.4 + pulse * 0.6));
}

fn night(canvas: &mut Canvas, time: f32) {
    stars(canvas, 0.035, time, during(time, 1.6, 4.0));
    let veil = during(time, 0.0, 1.6) - during(time, 2.4, 4.6) * 0.75;
    for row in 0..canvas.rows {
        for column in 0..canvas.columns {
            let edge = row.min(canvas.rows - 1 - row) as f32 / canvas.rows as f32 * 2.0;
            let depth =
                veil * 1.2 - edge + 0.25 * (chance(row, column) - 0.5) + 0.06 * (column as f32 / 9.0 + time).sin();
            if depth > 0.0 {
                let char = pick(&['░', '▒', '▓'], (depth * 1.6).min(0.99));
                canvas.put(row, column, char, shade((70, 45, 110), 0.35 + 0.4 * chance(column, row)));
            }
        }
    }
    let rise = during(time, 2.0, 4.2);
    if rise > 0.0 {
        let place = ((canvas.rows as f32 * (0.55 - 0.3 * rise)) as i32, (canvas.columns as f32 * 0.72) as i32);
        for step in 0..24 {
            canvas.round(place, 2.2, step as f32 / 24.0, '·', shade((120, 120, 170), rise * 0.6));
        }
        canvas.put(place.0, place.1, '☽', shade((235, 235, 255), rise));
    }
}

fn light(canvas: &mut Canvas, time: f32) {
    let center = middle(canvas);
    if time < 1.2 {
        let grow = during(time, 0.0, 1.2);
        for index in 0..12 {
            let flicker = chance(index, (time * 14.0) as i32);
            canvas.round(
                center,
                flicker * 3.0 * grow,
                index as f32 / 12.0,
                '·',
                shade((255, 240, 190), flicker * grow),
            );
        }
        canvas.put(center.0, center.1, pick(&['·', '∙', '✧', '✦'], grow), shade((255, 250, 220), 0.4 + grow * 0.6));
        return;
    }
    let blast = time - 1.2;
    let widest = (canvas.columns as f32 / 4.0).max(canvas.rows as f32);
    stars(canvas, 0.03, time, during(blast, 0.5, 3.0));
    for index in 0..canvas.columns * 3 {
        let (own, speed) = (chance(index, 5), 0.25 + chance(index, 6));
        let radius = widest * speed * (1.0 - (-blast * 0.9).exp()) * 1.3;
        let age = 1.0 - during(blast, 0.4 + speed, 3.4 + speed);
        if age > 0.05 {
            let color = mix((200, 60, 20), (255, 245, 200), age * chance(index, 7).sqrt());
            canvas.round(
                center,
                radius,
                own,
                pick(&['·', '✧', '*', '✦', '∙', '⊹'], chance(index, 8)),
                shade(color, age),
            );
        }
    }
    let glow = 0.75 + 0.25 * (time * 4.0).sin();
    for step in 0..16 {
        canvas.round(center, 1.6, step as f32 / 16.0, '░', shade((255, 200, 90), glow * 0.7));
    }
    canvas.put(center.0, center.1, '☉', shade((255, 240, 170), glow));
}

fn earth(canvas: &mut Canvas, time: f32) {
    stars(canvas, 0.02, time, 1.0);
    let rise = 1.0 - (1.0 - during(time, 0.0, 2.2)).powi(3);
    let bottom = canvas.rows - 3;
    for column in 0..canvas.columns {
        let x = column as f32 / canvas.columns as f32;
        let hills = 0.24 + 0.07 * (x * 7.0).sin() + 0.04 * (x * 19.0 + 1.0).sin();
        let peaks = (0.35 - (x - 0.3).abs() * 2.4).max(0.0) + (0.26 - (x - 0.62).abs() * 2.6).max(0.0);
        let height = ((hills + peaks) * canvas.rows as f32 * rise) as i32;
        let sea = (canvas.rows as f32 * 0.13 * rise) as i32;
        for up in 0..height.max(sea) {
            let row = bottom - up;
            let grain = 0.75 + 0.25 * chance(row, column);
            let (char, color) = if up >= height || (x > 0.78 && up < sea) {
                let wave = (x * 60.0 + time * 2.0 + up as f32).sin();
                (if wave > 0.3 { '≈' } else { '~' }, shade((60, 120, 210), 0.6 + 0.3 * wave))
            } else if peaks > 0.12 && up > height - 3 {
                (if up == height - 1 { '▲' } else { '█' }, shade((225, 225, 235), grain))
            } else if up > canvas.rows * 2 / 5 {
                ('█', shade((125, 115, 100), grain))
            } else {
                ('█', shade(mix((45, 80, 35), (85, 150, 60), up as f32 / height as f32), grain))
            };
            canvas.put(row, column, char, color);
        }
        // Trees where the land is low.
        if x < 0.76 && peaks < 0.03 && chance(column, 3) < 0.18 && during(time, 2.0, 3.6) > chance(column, 4) {
            canvas.put(bottom - height, column, '♣', (70, 170, 70));
        }
    }
    for bird in 0..3 {
        let column = (time * 9.0) as i32 * 2 - bird * 7 - 12;
        let wings = if (time * 5.0) as i32 % 2 == 0 { "─v─" } else { "╲v╱" };
        canvas.text(canvas.rows / 6 + bird % 2, column, wings, (150, 150, 165));
    }
}

const TITANS: [(&str, char, Rgb); 12] = [
    ("Κρόνος", '♄', (180, 160, 120)),
    ("Ρέα", '♁', (120, 160, 100)),
    ("Ωκεανός", '≈', (60, 120, 200)),
    ("Θεία", '☉', (255, 200, 80)),
    ("Ὑπερίων", '✦', (255, 180, 60)),
    ("Κοῖος", '⊛', (160, 140, 200)),
    ("Φοίβη", '☽', (180, 180, 220)),
    ("Τηθύς", '∿', (80, 150, 200)),
    ("Μνημοσύνη", '◈', (200, 160, 220)),
    ("Θέμις", '♎', (180, 180, 140)),
    ("Κρεῖος", '✧', (160, 120, 100)),
    ("Ἰαπετός", '⊹', (140, 100, 80)),
];

fn titans(canvas: &mut Canvas, time: f32) {
    stars(canvas, 0.015, time, 1.0);
    for (index, (name, sign, color)) in TITANS.into_iter().enumerate() {
        let since = time - index as f32 * 0.24;
        if since <= 0.0 {
            continue;
        }
        let row = canvas.rows * if index < 6 { 3 } else { 6 } / 10;
        let column = canvas.columns * (1 + index as i32 % 6) / 7;
        if since < 0.7 {
            for step in 0..20 {
                canvas.round((row, column), since * 6.0, step as f32 / 20.0, '·', shade(color, 0.5 - since * 0.6));
            }
        }
        let glow = during(since, 0.0, 0.4) * (0.85 + 0.15 * (time * 3.0 + index as f32).sin());
        canvas.text(row - 1, column - 1, "╭─╮", shade(color, glow * 0.4));
        canvas.put(row, column, sign, shade(color, glow));
        canvas.text(row + 1, column - 1, "╰─╯", shade(color, glow * 0.4));
        canvas.text(row + 2, column - kosmo_tui::width(name) as i32 / 2, name, shade(color, glow * 0.7));
    }
}

fn war(canvas: &mut Canvas, time: f32) {
    let (rows, columns) = (canvas.rows, canvas.columns);
    // Smoke gathers.
    for row in 0..rows {
        for column in 0..columns {
            let drift = chance(row, column + (time * 3.0) as i32);
            if drift < 0.05 * during(time, 0.0, 2.0) {
                canvas.put(row, column, '░', shade((120, 60, 40), 0.3 + drift * 6.0));
            }
        }
    }
    let sides: [(i32, [(char, Rgb); 4]); 2] = [
        (columns / 9, [('♄', (180, 160, 120)), ('≈', (60, 120, 200)), ('✦', (255, 180, 60)), ('⊹', (160, 120, 90))]),
        (
            columns * 8 / 9,
            [('♃', (255, 220, 80)), ('♆', (90, 130, 240)), ('☉', (255, 200, 80)), ('☽', (190, 190, 230))],
        ),
    ];
    for (column, fighters) in sides {
        for (index, (sign, color)) in fighters.into_iter().enumerate() {
            let shake = (chance((time * 12.0) as i32, index as i32) * 2.0) as i32;
            canvas.put(rows / 5 + index as i32 * (rows / 6).max(2), column + shake, sign, color);
        }
    }
    for shot in 0..14 {
        let begins = shot as f32 * 0.24;
        let flight = during(time, begins, begins + 0.7);
        if flight <= 0.0 || time > begins + 1.2 {
            continue;
        }
        let row = rows / 5 + (chance(shot, 9) * rows as f32 * 0.5) as i32;
        let (from, to) =
            if shot % 2 == 0 { (columns / 9 + 3, columns / 2) } else { (columns * 8 / 9 - 3, columns / 2) };
        let color = if shot % 2 == 0 { (230, 130, 60) } else { (120, 150, 255) };
        if flight < 1.0 {
            let column = from + ((to - from) as f32 * flight) as i32;
            let back = if shot % 2 == 0 { -1 } else { 1 };
            for tail in 0..5 {
                canvas.put(
                    row,
                    column + tail * back,
                    if tail == 0 { '●' } else { '─' },
                    shade(color, 1.0 - tail as f32 * 0.2),
                );
            }
        } else {
            let radius = (time - begins - 0.7) * 9.0;
            for step in 0..18 {
                let char = pick(&['*', '✦', '×', '⊹'], chance(step, shot));
                canvas.round((row, to), radius, step as f32 / 18.0, char, shade((255, 190, 80), 1.2 - radius / 5.0));
            }
        }
    }
    // Lightning, and at last the crack through everything.
    for bolt in 0..5 {
        let begins = 0.9 + bolt as f32 * 0.7;
        if (begins..begins + 0.22).contains(&time) {
            let mut column = (columns as f32 * (0.25 + 0.5 * chance(bolt, 11))) as i32;
            for row in 0..rows * 2 / 3 {
                let turn = chance(row, bolt + 20);
                let char = if turn < 0.33 {
                    '╱'
                } else if turn < 0.66 {
                    '╲'
                } else {
                    '│'
                };
                canvas.put(row, column, char, (240, 240, 255));
                column += if turn < 0.33 {
                    -1
                } else if turn < 0.66 {
                    1
                } else {
                    0
                };
            }
        }
    }
    let crack = (during(time, 3.4, 4.2) * rows as f32) as i32;
    for row in 0..crack {
        let column = columns / 2 + ((row as f32 * 0.9).sin() * 2.0) as i32;
        canvas.put(row, column, '║', (255, 120, 40));
        for (side, char) in [(-1, '░'), (1, '░')] {
            canvas.put(row, column + side, char, (150, 50, 15));
        }
    }
    let flash = during(time, 4.4, SCENE);
    if flash > 0.0 {
        for row in 0..rows {
            for column in 0..columns {
                if chance(row + 50, column) < flash {
                    canvas.put(row, column, '█', shade((255, 245, 225), 0.4 + 0.6 * flash));
                }
            }
        }
    }
}

const GLYPHS: [char; 12] = ['Κ', 'Ο', 'Σ', 'Μ', 'Ρ', 'Α', 'Τ', 'Ω', '☿', '♄', '♃', '✦'];

fn ruler(canvas: &mut Canvas, time: f32) {
    let fade = 1.0 - during(time, 2.4, 3.6);
    for column in (0..canvas.columns).filter(|_| fade > 0.0) {
        let speed = 8.0 + 14.0 * chance(column, 1);
        let length = 4 + (8.0 * chance(column, 2)) as i32;
        let head = (time * speed - chance(column, 3) * 20.0) as i32 % (canvas.rows + length);
        for tail in 0..length {
            let row = head - tail;
            let char = pick(&GLYPHS, chance(row + (time * 6.0) as i32, column));
            let light = fade * (1.0 - tail as f32 / length as f32);
            canvas.put(row, column, char, shade(if tail == 0 { (255, 230, 190) } else { (190, 60, 35) }, light));
        }
    }
    let top = canvas.rows / 2 - 5;
    let done = during(time, 1.0, 3.2);
    if canvas.columns >= LOGO_COLUMNS {
        logo(canvas, top, done);
    } else {
        canvas.centered(top + 3, "K O S M O K R A T O R", shade((255, 80, 50), done));
    }
    let gold = shade((255, 200, 80), during(time, 3.0, 4.0));
    let half = (LOGO_COLUMNS.min(canvas.columns - 4) as f32 / 2.0 * during(time, 2.8, 3.8)) as i32;
    for column in -half..=half {
        for row in [top - 2, top + 7] {
            canvas.put(
                row,
                canvas.columns / 2 + column,
                if column.abs() == half { '⟡' } else { '━' },
                shade(gold, 0.7),
            );
        }
    }
}

const SIGNS: [(char, Rgb); 12] = [
    ('♈', (220, 80, 80)),
    ('♉', (140, 160, 100)),
    ('♊', (200, 180, 100)),
    ('♋', (80, 120, 180)),
    ('♌', (220, 120, 60)),
    ('♍', (120, 160, 80)),
    ('♎', (180, 160, 200)),
    ('♏', (120, 60, 80)),
    ('♐', (200, 100, 60)),
    ('♑', (100, 130, 80)),
    ('♒', (100, 150, 200)),
    ('♓', (80, 100, 160)),
];

fn order(canvas: &mut Canvas, time: f32) {
    stars(canvas, 0.03, time, 1.0);
    let center = middle(canvas);
    let widest = (canvas.rows as f32 / 2.0 - 3.0).min(canvas.columns as f32 / 4.0 - 2.0).max(4.0);
    let shown = during(time, 0.0, 1.6);
    for (index, (sign, color)) in PLANETS.into_iter().enumerate() {
        let radius = widest * 0.82 * (index as f32 + 1.6) / (PLANETS.len() as f32 + 0.6);
        let steps = (radius * 9.0) as i32;
        for step in (0..steps).filter(|step| (*step as f32) < steps as f32 * shown) {
            canvas.round(center, radius, step as f32 / steps as f32, '·', (62, 54, 80));
        }
        // The inner ones are faster, as they are.
        let turn = chance(index as i32, 12) + time * 0.16 / (index as f32 + 1.0).powf(0.8);
        if during(time, 0.6 + index as f32 * 0.15, 0.9 + index as f32 * 0.15) > 0.0 {
            canvas.round(center, radius, turn, sign, color);
        }
    }
    canvas.put(center.0, center.1, '☉', shade((255, 220, 80), 0.8 + 0.2 * (time * 2.0).sin()));
    for (index, (sign, color)) in SIGNS.into_iter().enumerate() {
        let light = during(time, 1.6 + index as f32 * 0.12, 2.0 + index as f32 * 0.12);
        if light > 0.0 {
            canvas.round(center, widest, index as f32 / 12.0 + time / TAU * 0.01, sign, shade(color, light));
        }
    }
}

#[cfg(test)]
mod tests {
    use kosmo_tui::{Size, StyleSheet, Ui};

    use super::*;

    #[test]
    fn every_moment_can_be_drawn_at_every_size() {
        for (columns, rows) in [(1, 1), (20, 6), (80, 24), (140, 45)] {
            for chapter in &CHAPTERS {
                for step in 0..24 {
                    let mut canvas = Canvas::new(columns, rows);
                    (chapter.draw)(&mut canvas, step as f32 * 0.2);
                    assert!(canvas.lines().iter().all(|line| line.width() <= columns));
                }
            }
        }
    }

    #[test]
    fn it_begins_with_nothing_and_ends_with_a_key() {
        let mut ui: Ui<Msg> = Ui::new(StyleSheet::new());
        let theogony = ui.add(ui.root(), Theogony::default());
        ui.focus(theogony);
        let start = Instant::now();
        let mut text = |after: f32| {
            let frame = ui.frame(Size { columns: 100, rows: 30 }, start + Duration::from_secs_f32(after));
            frame.lines.iter().map(Line::text).collect::<Vec<_>>().join("\n")
        };
        text(0.0);
        assert!(text(0.8).contains("ΧΑΟΣ"));
        assert!(text(TITLE + SCENE - 0.1).contains("gaping void"));
        assert!(text(500.0).contains("The cosmos breathed."));
        let key = "x".parse::<kosmo_tui::Chord>().unwrap();
        ui.handle(&Event::Key(kosmo_tui::Key::new(key.code, key.mods)), Instant::now());
        assert_eq!(ui.take_messages(), [Msg::Back]);
    }
}
