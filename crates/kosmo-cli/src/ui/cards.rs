//! What happens in a conversation, one card each.

use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

use kosmo_agent::{AgentId, AgentState, FileChange};
use kosmo_tui::{Event, EventCx, Line, MouseButton, MouseKind, RenderCx, Span, TextStyle, Widget, wrap_text};
use serde_json::Value;

use super::{
    Msg,
    crew::{self, Crew, Mate, now_ms},
    diff, theme,
};
use crate::text;

/// Lines of a card that is closed.
const OUTPUT_LINES: usize = 5;
const DIFF_LINES: usize = 16;
const COMMAND_LINES: usize = 3;
/// Lines of a card that is open. Nobody reads more here.
const OPEN_LINES: usize = 400;
const SPIN: [&str; 8] = ["◜", "◠", "◝", "◞", "◡", "◟", "◜", "◠"];
const SPIN_STEP: Duration = Duration::from_millis(120);

struct Finished {
    output: String,
    is_error: bool,
    duration_ms: u64,
    changes: Vec<FileChange>,
}

/// A call of a tool with what came of it.
pub struct ToolCard {
    name: String,
    subject: String,
    folder: PathBuf,
    /// What it said last while it runs.
    progress: String,
    finished: Option<Finished>,
    open: bool,
}

impl ToolCard {
    pub fn new(name: &str, arguments: &Value, folder: PathBuf, open: bool) -> Self {
        Self {
            name: name.to_owned(),
            subject: crew::subject(name, arguments, &folder),
            folder,
            progress: String::new(),
            finished: None,
            open,
        }
    }

    /// Whether it only looks at things, which takes one line.
    pub fn is_quiet(&self) -> bool {
        matches!(
            self.name.as_str(),
            "file_read" | "grep" | "glob" | "web_fetch" | "web_search" | "memory_search" | "history" | "shell_output"
        )
    }

    pub fn set_progress(&mut self, text: &str) {
        text.clone_into(&mut self.progress);
    }

    pub fn finish(&mut self, output: &str, is_error: bool, duration_ms: u64, changes: &[FileChange]) {
        self.progress.clear();
        self.finished = Some(Finished { output: output.to_owned(), is_error, duration_ms, changes: changes.to_vec() });
    }

    /// The turn ended before the call did.
    pub fn abandon(&mut self) {
        if self.finished.is_none() {
            self.finish("Interrupted.", true, 0, &[]);
        }
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    fn head(&self, cx: &mut RenderCx) -> Vec<Line> {
        let (sign, label) = theme::tool(&self.name);
        let failed = self.finished.as_ref().is_some_and(|finished| finished.is_error);
        let mut line = Line::new();
        line.push(Span::new(sign, cx.part(if failed { "red" } else { "gold" })));
        line.push(Span::new(format!(" {label}  "), cx.part("gold")));
        let indent = line.width();
        let mut notes = Vec::new();
        if let Some(finished) = &self.finished {
            match finished.changes.as_slice() {
                [] if self.is_quiet() && !failed => notes.push(match finished.output.lines().count() {
                    1 => "1 line".to_owned(),
                    count => format!("{count} lines"),
                }),
                [] => {}
                changes => notes.extend(changes.iter().take(1).map(diff::summary)),
            }
            if finished.duration_ms >= 2000 {
                notes.push(text::elapsed(finished.duration_ms));
            }
        }
        let note = if notes.is_empty() { String::new() } else { format!("  {}", notes.join(" · ")) };
        let room = cx.columns().saturating_sub(indent).max(1);
        // Commands may go over several lines; other things take what one line has.
        let wanted = if self.name == "bash" { if self.open { OPEN_LINES } else { COMMAND_LINES } } else { 1 };
        let mut parts: Vec<Line> = if wanted == 1 {
            let room = room.saturating_sub(kosmo_tui::width(&note)).max(1);
            vec![Line::plain(self.subject.replace('\n', " ")).truncate(room, "…")]
        } else {
            wrap_text(&self.subject, room, &TextStyle::default())
        };
        let more = parts.len() > wanted;
        parts.truncate(wanted);
        if more && let Some(last) = parts.pop() {
            parts.push(cut(last, room));
        }
        let mut lines = Vec::new();
        for (index, part) in parts.into_iter().enumerate() {
            let mut next = if index == 0 { std::mem::take(&mut line) } else { Line::blank(indent) };
            next.append(part.inside(&cx.part(if self.is_quiet() { "dim" } else { "bright" })));
            lines.push(next);
        }
        if lines.is_empty() {
            lines.push(line);
        }
        if let Some(last) = lines.last_mut() {
            if self.finished.is_none() {
                let frame = cx.frame(cx.now() - Duration::from_millis(now_ms() % 960), SPIN_STEP);
                last.push(Span::new(format!(" {}", SPIN[frame % SPIN.len()]), cx.part("blue")));
            } else if last.width() + kosmo_tui::width(&note) <= cx.columns() {
                last.push(Span::new(note, cx.part("dim")));
            }
        }
        lines
    }

    fn output(&self, cx: &RenderCx, lines: &mut Vec<Line>) {
        let (output, failed) = match &self.finished {
            Some(finished) => (finished.output.as_str(), finished.is_error),
            None => (self.progress.as_str(), false),
        };
        let shown = match self.name.as_str() {
            _ if failed || self.open => true,
            "bash" | "shell_stop" | "agent_control" => true,
            _ if self.is_quiet() || self.name == "agent" => false,
            "file_write" | "file_edit" | "apply_patch" | "tasks" | "goal_update" | "memory_save" | "report" => false,
            _ => true,
        };
        if !shown || output.trim().is_empty() {
            return;
        }
        let columns = cx.columns().saturating_sub(4).max(1);
        // Cut before wrapping, for a line can be as long as a whole file.
        let all: Vec<&str> = output.trim_end().lines().collect();
        let limit = if self.open { OPEN_LINES } else { OUTPUT_LINES };
        // What a command says last matters most, and of other things the beginning.
        let from_end = self.name == "bash" && !self.open;
        let start = if from_end { all.len().saturating_sub(limit) } else { 0 };
        let part = &all[start..(start + limit).min(all.len())];
        let hidden = all.len() - part.len();
        let hint = || {
            let what = if self.open { "" } else { ", Ctrl+O shows them" };
            Line::styled(format!("  … {hidden} more lines{what}"), cx.part("faint"))
        };
        if hidden > 0 && from_end {
            lines.push(hint());
        }
        let style = cx.part(if failed { "red" } else { "dim" });
        for line in part {
            let short: String = line.chars().take(columns * 8).collect();
            let coloured = if failed { vec![Line::plain(text::visible(&short))] } else { Line::from_ansi(&short) };
            let wrapped: Vec<Line> = if self.open {
                coloured.into_iter().flat_map(|line| line.wrap(columns)).collect()
            } else {
                coloured.into_iter().map(|line| line.truncate(columns, "…")).collect()
            };
            for part in wrapped {
                let mut line = Line::styled("  ", TextStyle::default());
                line.push(Span::new("│ ", cx.part("faint")));
                line.append(part.inside(&style));
                lines.push(line);
            }
        }
        if hidden > 0 && !from_end {
            lines.push(hint());
        }
    }

    fn changes(&self, cx: &RenderCx, lines: &mut Vec<Line>) {
        let Some(finished) = self.finished.as_ref().filter(|finished| !finished.changes.is_empty()) else { return };
        let styles = diff::Styles::new(cx);
        let mut left = if self.open { OPEN_LINES } else { DIFF_LINES };
        let mut hidden = 0;
        for change in &finished.changes {
            if finished.changes.len() > 1 {
                let path = text::path(&change.path, &self.folder);
                let mut head = Line::styled(format!("  {path}"), cx.part("bright"));
                head.push(Span::new(format!("  {}", diff::summary(change)), cx.part("dim")));
                lines.push(head.truncate(cx.columns(), "…"));
            }
            let (drawn, total) = diff::draw(change, cx.columns().saturating_sub(2).max(1), left, &styles);
            hidden += total - total.min(left);
            left -= total.min(left);
            lines.extend(drawn.into_iter().map(|line| {
                let mut indented = Line::blank(2);
                indented.append(line);
                indented
            }));
        }
        if hidden > 0 {
            let what = if self.open { "" } else { ", Ctrl+O shows them" };
            lines.push(Line::styled(format!("  … {hidden} more lines{what}"), cx.part("faint")));
        }
    }
}

/// Ends a line that goes on out of sight.
fn cut(line: Line, columns: usize) -> Line {
    let mut line = line.truncate(columns.saturating_sub(1), "");
    line.push(Span::plain("…"));
    line
}

fn clicked(event: &Event) -> Option<usize> {
    match event {
        Event::Mouse(mouse) if mouse.kind == MouseKind::Press(MouseButton::Left) => Some(mouse.row),
        _ => None,
    }
}

impl Widget<Msg> for ToolCard {
    fn kind(&self) -> &'static str {
        "tool"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let mut lines = self.head(cx);
        self.changes(cx, &mut lines);
        self.output(cx, &mut lines);
        lines
    }

    fn handle(&mut self, event: &Event, _: &mut EventCx<Msg>) -> bool {
        let clicked = clicked(event).is_some();
        self.open ^= clicked;
        clicked
    }
}

/// What the model thought before it answered.
pub struct Thought {
    text: String,
    ended: bool,
    open: bool,
}

impl Thought {
    pub fn new(text: &str, open: bool) -> Self {
        Self { text: text.to_owned(), ended: false, open }
    }

    pub fn push(&mut self, text: &str) {
        self.text.push_str(text);
    }

    pub fn end(&mut self) {
        self.ended = true;
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }
}

impl Widget<Msg> for Thought {
    fn kind(&self) -> &'static str {
        "thought"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let mut head = Line::styled("☾ ", cx.part("violet"));
        let text = self.text.trim();
        if self.open {
            head.push(Span::new("Thoughts", cx.part("violet")));
            let mut lines = vec![head];
            let columns = cx.columns().saturating_sub(2).max(1);
            for part in wrap_text(&text::visible(text), columns, &cx.part("dim").italic()) {
                let mut line = Line::blank(2);
                line.append(part);
                lines.push(line);
            }
            return lines;
        }
        // While it thinks, the latest line tells where it is.
        let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        let line = if self.ended { lines.next() } else { lines.next_back() };
        let line = line.unwrap_or("…").trim_matches(['*', '#', ' ']);
        head.push(Span::new(text::visible(line), cx.part("dim").italic()));
        vec![head.truncate(cx.columns(), "…")]
    }

    fn handle(&mut self, event: &Event, _: &mut EventCx<Msg>) -> bool {
        let clicked = clicked(event).is_some();
        self.open ^= clicked;
        clicked
    }
}

/// The agents that one call started, as they work.
pub struct CrewCard {
    crew: Rc<RefCell<Crew>>,
    pub started: Vec<AgentId>,
    /// Which agent each row shows.
    rows: Vec<AgentId>,
}

const CARD_ROWS: usize = 12;

impl CrewCard {
    pub fn new(crew: Rc<RefCell<Crew>>) -> Self {
        Self { crew, started: Vec::new(), rows: Vec::new() }
    }
}

impl Widget<Msg> for CrewCard {
    fn kind(&self) -> &'static str {
        "crew"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let crew = self.crew.borrow();
        let tree = crew.tree(&self.started);
        let counts = Crew::counts(tree.iter().map(|(_, mate)| *mate));
        let mut head = Line::styled("◉ Agents  ", cx.part("gold"));
        let progress = match counts.total {
            0 => "getting ready".to_owned(),
            total => format!("{} of {total} done", counts.done),
        };
        head.push(Span::new(progress, cx.part("bright")));
        for (count, what, style) in
            [(counts.working, "at work", "blue"), (counts.waiting, "waiting", "dim"), (counts.failed, "failed", "red")]
        {
            if count > 0 {
                head.push(Span::new(format!(" · {count} {what}"), cx.part(style)));
            }
        }
        let mut lines = vec![head.truncate(cx.columns(), "…")];
        // Those that are done make room for the others.
        let mut shown: Vec<&(usize, &Mate)> = tree.iter().collect();
        if shown.len() > CARD_ROWS {
            shown.sort_by_key(|(_, mate)| mate.state.is_final());
            shown.truncate(CARD_ROWS);
            shown.sort_by_key(|(_, mate)| tree.iter().position(|(_, other)| other.id == mate.id));
        }
        self.rows = shown.iter().map(|(_, mate)| mate.id.clone()).collect();
        let names = shown.iter().map(|(depth, mate)| depth * 2 + mate.id.as_str().chars().count()).max().unwrap_or(0);
        for (depth, mate) in &shown {
            lines.push(mate_row(mate, *depth, names.min(28), cx));
        }
        if tree.len() > shown.len() {
            let rest = tree.len() - shown.len();
            lines.push(Line::styled(format!("  … {rest} more, Ctrl+S shows all"), cx.part("faint")));
        }
        lines
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        let Some(id) = clicked(event).and_then(|row| self.rows.get(row.checked_sub(1)?)) else { return false };
        cx.emit(Msg::Open(id.clone()));
        true
    }
}

/// The sign for a state and the part that colours it.
pub fn sign(mate: &Mate, cx: &mut RenderCx) -> (&'static str, &'static str) {
    match mate.state {
        _ if mate.asks => ("?", "gold"),
        AgentState::Running => {
            cx.wake_in(Duration::from_secs(1));
            let start = cx.now() - Duration::from_millis(now_ms() % 960);
            (SPIN[cx.frame(start, SPIN_STEP) % SPIN.len()], "blue")
        }
        AgentState::Checking => ("◈", "violet"),
        AgentState::Waiting | AgentState::Queued => ("◌", "dim"),
        AgentState::Paused => ("‖", "gold"),
        AgentState::Done => ("✓", "green"),
        AgentState::Failed => ("✗", "red"),
        AgentState::Cancelled => ("■", "dim"),
    }
}

/// An agent in one row: state, name, role, what it does, time and cost.
pub fn mate_row(mate: &Mate, depth: usize, names: usize, cx: &mut RenderCx) -> Line {
    let (sign, colour) = sign(mate, cx);
    let mut line = Line::blank(2 + depth * 2);
    line.push(Span::new(format!("{sign} "), cx.part(colour)));
    let name = Line::styled(mate.id.as_str(), cx.part("bright")).truncate(names.max(6), "…");
    line.append(name);
    line.pad(4 + names, &TextStyle::default());
    line.push(Span::new(format!("  {:<8} ", mate.brief.role), cx.part("violet")));

    let mut end = Vec::new();
    end.extend(mate.worked_ms().map(text::elapsed));
    end.extend(mate.cost.filter(|cost| *cost >= 0.005).map(|cost| format!("${cost:.2}")));
    let end = end.join(" · ");
    let room = cx.columns().saturating_sub(line.width() + kosmo_tui::width(&end) + 2);
    if room >= 10 {
        let colour = if mate.state == AgentState::Failed { "red" } else { "dim" };
        line.append(Line::styled(mate.line(), cx.part(colour)).truncate(room, "…"));
    }
    line.pad(cx.columns().saturating_sub(kosmo_tui::width(&end)), &TextStyle::default());
    line.push(Span::new(end, cx.part("faint")));
    line.truncate(cx.columns(), "")
}
