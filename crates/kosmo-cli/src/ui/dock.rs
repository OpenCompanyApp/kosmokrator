//! What is below the conversation: tasks, what goes on, and where things are.

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use kosmo_agent::{AgentId, ContextUse, Task, TaskStatus};
use kosmo_llm::Effort;
use kosmo_tui::{Color, Event, EventCx, Line, MouseButton, MouseKind, RenderCx, Span, TextStyle, Widget};

use super::{
    Msg,
    cards::sign,
    crew::{Crew, now_ms},
};
use crate::text;

const PHRASES: [&str; 15] = [
    "◈ Consulting the Oracle at Delphi",
    "♃ Aligning the celestial spheres",
    "⚡ Channeling Prometheus' fire",
    "♄ Weaving the threads of Fate",
    "☽ Reading the astral charts",
    "♂ Invoking the nine Muses",
    "♆ Traversing the Aether",
    "♅ Deciphering cosmic glyphs",
    "⚡ Summoning Athena's wisdom",
    "☉ Attuning to the Music of the Spheres",
    "♃ Gazing into the cosmic void",
    "◈ Unraveling the Labyrinth",
    "♆ Communing with the Titans",
    "♄ Forging in Hephaestus' workshop",
    "☽ Scrying the heavens",
];
const SUMMARIZING: [&str; 4] = [
    "⧫ Condensing the cosmic record",
    "⧫ Distilling the essence of memory",
    "⧫ Weaving threads of context",
    "⧫ Forging a compact chronicle",
];
const BREATH: f32 = 3.0;
const BREATH_STEP: Duration = Duration::from_millis(100);
const MAX_TASKS: usize = 6;

/// Shows that an agent works, and since when.
pub struct Working {
    phrase: &'static str,
    began_ms: u64,
    began: Instant,
    /// What makes it wait.
    trouble: Option<String>,
    hint: &'static str,
}

impl Working {
    pub fn new(began_ms: u64) -> Self {
        let phrase = PHRASES[began_ms as usize % PHRASES.len()];
        Self { phrase, began_ms, began: Instant::now(), trouble: None, hint: "Esc interrupts" }
    }

    pub fn summarize(&mut self) {
        self.phrase = SUMMARIZING[now_ms() as usize % SUMMARIZING.len()];
        self.trouble = None;
    }

    pub fn think(&mut self) {
        if SUMMARIZING.contains(&self.phrase) {
            self.phrase = PHRASES[now_ms() as usize % PHRASES.len()];
        }
        self.trouble = None;
    }

    pub fn set_trouble(&mut self, text: String) {
        self.trouble = Some(text);
    }

    pub fn is_in_trouble(&self) -> bool {
        self.trouble.is_some()
    }
}

impl Widget<Msg> for Working {
    fn kind(&self) -> &'static str {
        "working"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        cx.wake_in(Duration::from_secs(1));
        let from = cx.part("ember").fg.unwrap_or(Color::RED);
        let to = cx.part("fire").fg.unwrap_or(Color::RED);
        let time = cx.frame(self.began, BREATH_STEP) as f32 * BREATH_STEP.as_secs_f32();
        let breath = (1.0 - (time / BREATH * std::f32::consts::TAU).cos()) / 2.0;
        let mut line = match &self.trouble {
            Some(trouble) => Line::styled(format!("⚠ {}", text::one_line(trouble, 300)), cx.part("red")),
            None => Line::styled(format!("{}…", self.phrase), TextStyle::new().fg(from.mix(to, breath))),
        };
        let time = text::elapsed(now_ms().saturating_sub(self.began_ms));
        let end = Line::styled(format!("  {time} · {}", self.hint), cx.part("dim"));
        line = line.truncate(cx.columns().saturating_sub(end.width()), "…");
        line.append(end);
        vec![line.truncate(cx.columns(), "")]
    }
}

/// The agent's plan.
#[derive(Default)]
pub struct Tasks(pub Vec<Task>);

impl Tasks {
    pub fn is_over(&self) -> bool {
        self.0.iter().all(|task| matches!(task.status, TaskStatus::Completed | TaskStatus::Cancelled))
    }
}

impl Widget<Msg> for Tasks {
    fn kind(&self) -> &'static str {
        "tasks"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let done = self.0.iter().filter(|task| task.status == TaskStatus::Completed).count();
        let mut head = Line::styled("☰ Tasks  ", cx.part("gold"));
        head.push(Span::new(format!("{done} of {}", self.0.len()), cx.part("dim")));
        let mut lines = vec![head];
        // What is going on and what comes next, with one line of what was before.
        let current =
            self.0.iter().position(|task| matches!(task.status, TaskStatus::InProgress | TaskStatus::Pending));
        let start = current.unwrap_or(0).saturating_sub(1).min(self.0.len().saturating_sub(MAX_TASKS));
        for task in self.0.iter().skip(start).take(MAX_TASKS) {
            let (sign, colour, style) = match task.status {
                TaskStatus::Pending => ("☐", "dim", "dim"),
                TaskStatus::InProgress => ("▸", "fire", "bright"),
                TaskStatus::Completed => ("☑", "green", "dim"),
                TaskStatus::Cancelled => ("☒", "dim", "strike"),
            };
            let mut line = Line::styled(format!("  {sign} "), cx.part(colour));
            line.push(Span::new(text::one_line(&task.title, 300), cx.part(style)));
            lines.push(line.truncate(cx.columns(), "…"));
        }
        let rest = self.0.len().saturating_sub(start + MAX_TASKS);
        if rest > 0 {
            lines.push(Line::styled(format!("    … {rest} more"), cx.part("faint")));
        }
        lines
    }
}

/// How the swarm is doing, in one line.
pub struct Strip(pub Rc<RefCell<Crew>>);

impl Widget<Msg> for Strip {
    fn kind(&self) -> &'static str {
        "strip"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let crew = self.0.borrow();
        let counts = Crew::counts(crew.iter());
        let mut line = Line::styled("◉ Swarm  ", cx.part("gold"));
        let parts = [
            (counts.working, "at work", "blue"),
            (counts.waiting, "waiting", "dim"),
            (counts.done, "done", "green"),
            (counts.failed, "failed", "red"),
        ];
        for (index, (count, what, colour)) in parts.into_iter().filter(|(count, ..)| *count > 0).enumerate() {
            let dot = if index > 0 { " · " } else { "" };
            line.push(Span::new(format!("{dot}{count} {what}"), cx.part(colour)));
        }
        line.push(Span::new("  Ctrl+S shows them", cx.part("faint")));
        vec![line.truncate(cx.columns(), "…")]
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        let clicked = matches!(event, Event::Mouse(mouse) if mouse.kind == MouseKind::Press(MouseButton::Left));
        if clicked {
            cx.emit(Msg::Dashboard);
        }
        clicked
    }
}

/// Which agent is being looked at.
pub struct ViewBar {
    pub crew: Rc<RefCell<Crew>>,
    pub agent: AgentId,
}

impl Widget<Msg> for ViewBar {
    fn kind(&self) -> &'static str {
        "bar"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let crew = self.crew.borrow();
        let Some(mate) = crew.get(&self.agent) else { return Vec::new() };
        let (sign, colour) = sign(mate, cx);
        let mut line = Line::styled(format!("{sign} "), cx.part(colour));
        line.push(Span::new(mate.id.as_str(), cx.part("bright")));
        line.push(Span::new(format!("  {}", mate.brief.role), cx.part("violet")));
        let mut details = vec![mate.state.name().to_owned()];
        details.extend(mate.worked_ms().map(text::elapsed));
        details.extend(mate.cost.map(|cost| format!("${cost:.2}")));
        line.push(Span::new(format!("  {}", details.join(" · ")), cx.part("dim")));
        let end = Line::styled("Esc goes back", cx.part("dim"));
        line = line.truncate(cx.columns().saturating_sub(end.width() + 1), "…");
        line.pad(cx.columns().saturating_sub(end.width()), &TextStyle::default());
        line.append(end);
        vec![line.truncate(cx.columns(), "")]
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        let clicked = matches!(event, Event::Mouse(mouse) if mouse.kind == MouseKind::Press(MouseButton::Left));
        if clicked {
            cx.emit(Msg::Back);
        }
        clicked
    }
}

/// The last line of the screen.
#[derive(Debug, Clone)]
pub struct Status {
    pub model: String,
    pub effort: Effort,
    pub context: ContextUse,
    pub cost: Option<f64>,
    pub prometheus: bool,
    pub read_only: bool,
    /// The folder and the branch.
    pub place: String,
    /// The end of the conversation is out of view.
    pub earlier: bool,
    /// Something to say for a moment, instead of all this.
    pub hint: Option<String>,
}

impl Widget<Msg> for Status {
    fn kind(&self) -> &'static str {
        "status"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let columns = cx.columns();
        if let Some(hint) = &self.hint {
            return vec![Line::styled(hint, cx.part("gold")).truncate(columns, "…")];
        }
        let dim = cx.part("dim");
        let mut flags = Line::new();
        if self.earlier {
            flags.push(Span::new("↓ Ctrl+End to the end ", cx.part("gold")));
        }
        if self.prometheus {
            flags.push(Span::new("⚡ Prometheus ", cx.part("fire")));
        }
        if self.read_only {
            flags.push(Span::new("☽ read only ", cx.part("violet")));
        }
        let mut line = Line::styled(&self.model, cx.part("bright"));
        line.push(Span::new(format!(" · {}", self.effort.as_str()), dim.clone()));
        if self.context.used > 0 && self.context.window > 0 {
            let used = self.context.used as f64 / self.context.window as f64;
            let colour = match used {
                0.75.. => "red",
                0.5.. => "gold",
                _ => "green",
            };
            let full = ((used * 8.0).round() as usize).min(8);
            line.push(Span::new("  ", dim.clone()));
            line.push(Span::new("━".repeat(full), cx.part(colour)));
            line.push(Span::new("━".repeat(8 - full), cx.part("faint")));
            line.push(Span::new(format!(" {:.0}%", used * 100.0), dim.clone()));
        }
        if let Some(cost) = self.cost.filter(|cost| *cost > 0.0) {
            line.push(Span::new(format!("  ${cost:.2}"), dim.clone()));
        }
        let mut end = flags;
        end.push(Span::new(&self.place, cx.part("faint")));
        // The place goes first when there isn't room for everything.
        if line.width() + end.width() + 2 > columns {
            let mut short = Line::new();
            for span in end.spans().iter().take(end.spans().len().saturating_sub(1)) {
                short.push(span.clone());
            }
            end = short;
        }
        line = line.truncate(columns.saturating_sub(end.width() + 1), "…");
        line.pad(columns.saturating_sub(end.width()), &TextStyle::default());
        line.append(end);
        vec![line.truncate(columns, "")]
    }
}
