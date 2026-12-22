//! All agents at a glance.

use std::{cell::RefCell, rc::Rc};

use kosmo_agent::{AgentId, AgentState};
use kosmo_tui::{
    Chord, Event, EventCx, KeyCode, Line, MouseButton, MouseKind, RenderCx, Span, TextStyle, Widget, wrap_text,
};

use super::{
    Msg,
    cards::mate_row,
    crew::{Crew, Mate},
};
use crate::text;

/// What can be done with the agent that is selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deed {
    Message,
    /// Pauses it, or lets it go on.
    Pause,
    Stop,
}

pub struct Dashboard {
    crew: Rc<RefCell<Crew>>,
    selected: Option<AgentId>,
    /// The agents in the order they were drawn, and the first one in view.
    shown: Vec<AgentId>,
    first: usize,
    list_row: usize,
    list_rows: usize,
}

impl Dashboard {
    pub fn new(crew: Rc<RefCell<Crew>>, selected: Option<AgentId>) -> Self {
        Self { crew, selected, shown: Vec::new(), first: 0, list_row: 0, list_rows: 1 }
    }

    fn position(&self) -> usize {
        self.shown.iter().position(|id| Some(id) == self.selected.as_ref()).unwrap_or(0)
    }

    fn head(crew: &Crew, cx: &RenderCx) -> Vec<Line> {
        let counts = Crew::counts(crew.iter());
        let mut line = Line::styled("◉ Swarm", cx.part("fire"));
        for (count, what, colour) in [
            (counts.working, "at work", "blue"),
            (counts.waiting, "waiting", "dim"),
            (counts.done, "done", "green"),
            (counts.failed, "failed", "red"),
        ] {
            if count > 0 {
                line.push(Span::new(format!("   {count} {what}"), cx.part(colour)));
            }
        }
        let cost: f64 = crew.iter().filter_map(|mate| mate.cost).sum();
        let tokens: u64 = crew.iter().map(|mate| mate.usage.input + mate.usage.output).sum();
        let spent = if cost > 0.0 {
            format!("{} tokens · ${cost:.2}", text::count(tokens))
        } else {
            format!("{} tokens", text::count(tokens))
        };
        line = line.truncate(cx.columns().saturating_sub(spent.len() + 1), "…");
        line.pad(cx.columns().saturating_sub(kosmo_tui::width(&spent)), &TextStyle::default());
        line.push(Span::new(spent, cx.part("dim")));

        let total = counts.total.max(1);
        let bar = cx.columns();
        let done = (counts.done + counts.failed) * bar / total;
        let mut progress = Line::styled("━".repeat(done), cx.part("green"));
        progress.push(Span::new("━".repeat(bar - done), cx.part("faint")));
        vec![line, progress]
    }

    fn details(mate: &Mate, rows: usize, cx: &RenderCx) -> Vec<Line> {
        let columns = cx.columns();
        let mut lines = vec![Line::styled("─".repeat(columns), cx.part("faint"))];
        let mut facts = vec![format!("{} · {}", mate.id, mate.brief.role), mate.state.name().to_owned()];
        if !mate.detail.is_empty() {
            facts.push(mate.detail.clone());
        }
        facts.extend(mate.brief.model.clone());
        facts.push(format!("{} tool call{}", mate.tools, if mate.tools == 1 { "" } else { "s" }));
        facts.push(format!("{} tokens", text::count(mate.usage.input + mate.usage.output)));
        if mate.context.window > 0 && mate.context.used > 0 {
            facts.push(format!("context {}%", mate.context.used * 100 / mate.context.window));
        }
        if !mate.brief.depends_on.is_empty() {
            let names: Vec<&str> = mate.brief.depends_on.iter().map(AgentId::as_str).collect();
            facts.push(format!("after {}", names.join(", ")));
        }
        facts.extend(mate.brief.group.as_ref().map(|group| format!("group {group}")));
        lines.push(Line::styled(text::visible(&facts.join(" · ")), cx.part("violet")).truncate(columns, "…"));
        let (label, body) = match &mate.report {
            Some(report) => ("Result: ", report.text.as_str()),
            None => ("Task: ", mate.brief.task.as_str()),
        };
        let colour = if mate.state == AgentState::Failed { "red" } else { "dim" };
        // Enough for the rows there are, however long it is.
        let body: String = body.chars().take(columns * rows).collect();
        lines.extend(wrap_text(&text::visible(&format!("{label}{body}")), columns, &cx.part(colour)));
        lines.truncate(rows);
        lines
    }
}

const HINT: &str = "Enter opens · m message · p pause · s stop · S stop all · Esc closes";

impl Widget<Msg> for Dashboard {
    fn kind(&self) -> &'static str {
        "dashboard"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let crew = self.crew.clone();
        let crew = crew.borrow();
        let tree = crew.tree(&crew.roots());
        self.shown = tree.iter().map(|(_, mate)| mate.id.clone()).collect();
        let mut lines = Self::head(&crew, cx);
        if tree.is_empty() {
            lines.push(Line::new());
            lines.push(Line::styled(
                "There are no agents yet. Ask for some, or start a recipe such as :team.",
                cx.part("dim"),
            ));
            return lines;
        }
        let position = self.position();
        self.selected = self.shown.get(position).cloned();

        let rows = cx.rows();
        let detail_rows = (rows / 3).clamp(3, 10);
        self.list_rows = rows.saturating_sub(lines.len() + detail_rows + 2).max(1).min(tree.len());
        self.first = self.first.clamp((position + 1).saturating_sub(self.list_rows), position);
        self.first = self.first.min(tree.len() - self.list_rows);
        self.list_row = lines.len() + 1;
        let above = if self.first > 0 { format!("↑ {} more", self.first) } else { String::new() };
        lines.push(Line::styled(above, cx.part("faint")));
        let names = tree.iter().map(|(depth, mate)| depth * 2 + mate.id.as_str().chars().count()).max().unwrap_or(0);
        for (index, (depth, mate)) in tree.iter().enumerate().skip(self.first).take(self.list_rows) {
            let mut line = mate_row(mate, *depth, names.min(28), cx);
            if index == position {
                let raised = cx.part("raised");
                line.pad(cx.columns(), &TextStyle::default());
                let mut marked = Line::styled("›", cx.part("gold"));
                marked.append(line.slice(1..usize::MAX));
                line = marked.inside(&raised);
            }
            lines.push(line);
        }
        let below = tree.len() - self.first - self.list_rows;
        if below > 0 {
            lines.push(Line::styled(format!("↓ {below} more"), cx.part("faint")));
        }
        lines.extend(Self::details(tree[position].1, detail_rows, cx));
        lines.push(Line::styled(HINT, cx.part("faint")).truncate(cx.columns(), "…"));
        lines
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        let select = |this: &mut Self, position: usize| {
            this.selected = this.shown.get(position.min(this.shown.len().saturating_sub(1))).cloned();
        };
        let position = self.position();
        match event {
            Event::Mouse(mouse) => match mouse.kind {
                MouseKind::Press(MouseButton::Left) => {
                    let Some(row) = mouse.row.checked_sub(self.list_row).filter(|row| *row < self.list_rows) else {
                        return false;
                    };
                    let clicked = self.first + row;
                    if clicked == position {
                        cx.emit(Msg::Open(self.shown[clicked].clone()));
                    }
                    select(self, clicked);
                }
                MouseKind::WheelUp => select(self, position.saturating_sub(1)),
                MouseKind::WheelDown => select(self, position + 1),
                _ => return false,
            },
            Event::Key(key) => {
                let is = |code| key.is(Chord::key(code));
                let deed = match key.text.filter(|_| !key.mods.ctrl && !key.mods.alt) {
                    Some('m') => Some(Deed::Message),
                    Some('p') => Some(Deed::Pause),
                    Some('s') => Some(Deed::Stop),
                    Some('S') => {
                        cx.emit(Msg::StopAll);
                        return true;
                    }
                    _ => None,
                };
                if let Some(deed) = deed {
                    if let Some(id) = self.selected.clone() {
                        cx.emit(Msg::Do(deed, id));
                    }
                } else if is(KeyCode::Enter) {
                    if let Some(id) = self.selected.clone() {
                        cx.emit(Msg::Open(id));
                    }
                } else if is(KeyCode::Up) || key.text == Some('k') {
                    select(self, position.saturating_sub(1));
                } else if is(KeyCode::Down) || key.text == Some('j') {
                    select(self, position + 1);
                } else if is(KeyCode::PageUp) {
                    select(self, position.saturating_sub(self.list_rows));
                } else if is(KeyCode::PageDown) {
                    select(self, position + self.list_rows);
                } else if is(KeyCode::Home) {
                    select(self, 0);
                } else if is(KeyCode::End) {
                    select(self, usize::MAX);
                } else {
                    return false;
                }
            }
            _ => return false,
        }
        true
    }

    fn focusable(&self) -> bool {
        true
    }
}
