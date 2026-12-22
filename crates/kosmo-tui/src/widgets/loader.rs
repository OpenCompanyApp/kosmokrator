use std::time::{Duration, Instant};

use crate::text::{Line, Span};
use crate::widget::{RenderCx, Widget};

const DOTS: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// A moving sign with a message, for work of unknown length.
pub struct Loader {
    frames: Vec<String>,
    step: Duration,
    message: Line,
    started: Option<Instant>,
    /// Shown in place of the moving sign once the work is over.
    done: Option<String>,
}

impl Loader {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            frames: DOTS.map(str::to_owned).to_vec(),
            step: Duration::from_millis(80),
            message: Line::plain(message),
            started: None,
            done: None,
        }
    }

    /// The signs to go through, each shown for `step`.
    pub fn frames<S: Into<String>>(mut self, frames: impl IntoIterator<Item = S>, step: Duration) -> Self {
        self.frames = frames.into_iter().map(Into::into).collect();
        self.step = step;
        self
    }

    pub fn set_message(&mut self, message: Line) {
        self.message = message;
    }

    /// Stops moving and shows `sign`.
    pub fn finish(&mut self, sign: impl Into<String>) {
        self.done = Some(sign.into());
    }
}

impl<M: 'static> Widget<M> for Loader {
    fn kind(&self) -> &'static str {
        "loader"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let started = *self.started.get_or_insert(cx.now());
        let sign = match &self.done {
            Some(sign) => sign,
            None if self.frames.is_empty() => "",
            None => &self.frames[cx.frame(started, self.step) % self.frames.len()],
        };
        let mut line = Line::new();
        if !sign.is_empty() {
            line.push(Span::new(sign, cx.part("spinner")));
            line.push(Span::plain(" "));
        }
        line.append(self.message.clone().inside(&cx.part("message")));
        vec![line.truncate(cx.columns(), "…")]
    }
}
