//! Prints a Markdown file: `cargo run --example markdown -- README.md [columns]`.

use std::time::Instant;

use kosmo_tui::widgets::Markdown;
use kosmo_tui::{Size, StyleSheet, Ui};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "README.md".into());
    let columns = args.next().and_then(|columns| columns.parse().ok()).unwrap_or(100);
    let plain = args.next().is_some();
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let mut ui: Ui<()> = Ui::new(StyleSheet::defaults());
    ui.add(ui.root(), Markdown::new(text));
    for line in ui.frame(Size { columns, rows: 24 }, Instant::now()).lines.iter() {
        println!("{}", if plain { line.text() } else { line.to_ansi() });
    }
}
