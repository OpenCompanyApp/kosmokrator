use crate::text::{Line, Span};
use crate::widget::{RenderCx, Widget};

/// Parts of a full block, by eighths.
const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];

/// How far something is, as a bar.
pub struct Progress {
    /// From 0 to 1.
    done: f64,
    label: Line,
    max_columns: usize,
}

impl Progress {
    pub fn new(done: f64) -> Self {
        let mut progress = Self { done: 0.0, label: Line::new(), max_columns: 40 };
        progress.set(done);
        progress
    }

    /// The widest the bar gets, without its label.
    pub fn max_columns(mut self, columns: usize) -> Self {
        self.max_columns = columns;
        self
    }

    pub fn set(&mut self, done: f64) {
        self.done = if done.is_finite() { done.clamp(0.0, 1.0) } else { 0.0 };
    }

    /// Shown after the bar.
    pub fn set_label(&mut self, label: Line) {
        self.label = label;
    }
}

impl<M: 'static> Widget<M> for Progress {
    fn kind(&self) -> &'static str {
        "progress"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let label = if self.label.is_empty() { 0 } else { self.label.width() + 1 };
        let columns = cx.columns().saturating_sub(label).min(self.max_columns);
        let eighths = (self.done * (columns * 8) as f64).round() as usize;
        let bar = "█".repeat(eighths / 8) + PARTS[eighths % 8];
        let rest = "░".repeat(columns - eighths.div_ceil(8));
        let mut line = Line::new();
        line.push(Span::new(bar, cx.part("bar")));
        line.push(Span::new(rest, cx.part("rest")));
        if label > 0 {
            line.push(Span::plain(" "));
            line.append(self.label.clone());
        }
        vec![line.truncate(cx.columns(), "…")]
    }
}
