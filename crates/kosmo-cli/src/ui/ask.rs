//! What agents want to know: whether they may do something, or the answer to a question.

use kosmo_agent::{Action, AgentCommand, AgentId, Answer, ApprovalRequest, Decision, Question};
use kosmo_tui::{
    Chord, Event, EventCx, Key, KeyCode, Line, MouseButton, MouseKind, RenderCx, Span, TextStyle, Widget,
    widgets::Input, wrap_text,
};

use super::{Msg, theme};
use crate::text;

/// Lines of what is asked that show before it is opened.
const LINES: usize = 12;

#[derive(Debug, Clone, PartialEq)]
pub struct Asking {
    pub agent: AgentId,
    pub id: String,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq)]
pub enum What {
    Approval(ApprovalRequest),
    Question(Question),
}

struct Choice {
    label: String,
    description: String,
    /// The key that chooses it, beside its number.
    key: Option<char>,
}

pub struct Panel {
    asking: Asking,
    /// How many more wait behind this one.
    more: usize,
    choices: Vec<Choice>,
    /// The row after the choices is for the user's own words.
    selected: usize,
    checked: Vec<bool>,
    words: Input<Msg>,
    open: bool,
    /// Which choice each drawn row belongs to.
    rows: Vec<Option<usize>>,
}

impl Panel {
    pub fn new(asking: Asking, more: usize) -> Self {
        let choice = |label: &str, description: &str, key| Choice {
            label: text::visible(label).replace('\n', " "),
            description: text::visible(description).replace('\n', " "),
            key,
        };
        let choices: Vec<Choice> = match &asking.what {
            What::Approval(request) => {
                let mut choices = vec![choice("Yes", "", Some('y'))];
                if !request.session.is_empty() {
                    choices.push(choice("Yes, for this whole session", &request.session, Some('a')));
                }
                choices.push(choice("No", "", Some('n')));
                choices
            }
            What::Question(question) => {
                question.options.iter().map(|option| choice(&option.label, &option.description, None)).collect()
            }
        };
        let words = Input::new().prompt(Line::new()).on_submit(Msg::Words);
        let checked = vec![false; choices.len()];
        Self { asking, more, choices, selected: 0, checked, words, open: false, rows: Vec::new() }
    }

    pub fn asking(&self) -> &Asking {
        &self.asking
    }

    pub fn set_more(&mut self, more: usize) {
        self.more = more;
    }

    pub fn more(&self) -> usize {
        self.more
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    fn is_question(&self) -> bool {
        matches!(self.asking.what, What::Question(_))
    }

    fn is_multiple(&self) -> bool {
        matches!(&self.asking.what, What::Question(question) if question.multiple)
    }

    fn writes(&self) -> bool {
        self.selected == self.choices.len()
    }

    /// What the user's own words mean.
    pub fn say(&self, words: &str) -> Option<AgentCommand> {
        let words = words.trim();
        if words.is_empty() {
            return None;
        }
        Some(self.answer(if self.is_question() {
            Reply::Answer(Some(words.to_owned()))
        } else {
            Reply::Decide(Decision::Deny { feedback: Some(words.to_owned()) })
        }))
    }

    fn answer(&self, reply: Reply) -> AgentCommand {
        let id = self.asking.id.clone();
        match reply {
            Reply::Decide(decision) => AgentCommand::ResolveApproval { id, decision },
            Reply::Answer(answer) => AgentCommand::Answer { id, answer: answer.map(Answer) },
        }
    }

    fn choose(&self, index: usize) -> AgentCommand {
        self.answer(match &self.asking.what {
            What::Approval(_) => Reply::Decide(match self.choices[index].key {
                Some('y') => Decision::Allow,
                Some('a') => Decision::AllowForSession,
                _ => Decision::Deny { feedback: None },
            }),
            What::Question(question) => {
                let all = question.options.iter().zip(&self.checked).enumerate();
                let checked: Vec<&str> = all
                    .filter(|(at, (_, checked))| question.multiple && (**checked || *at == index))
                    .map(|(_, (option, _))| option.label.as_str())
                    .collect();
                let one = question.options[index].label.clone();
                Reply::Answer(Some(if checked.is_empty() { one } else { checked.join(", ") }))
            }
        })
    }

    fn refuse(&self) -> AgentCommand {
        self.answer(if self.is_question() {
            Reply::Answer(None)
        } else {
            Reply::Decide(Decision::Deny { feedback: None })
        })
    }

    fn press(&mut self, key: &Key, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        let is = |code| key.is(Chord::key(code));
        let last = self.choices.len();
        if is(KeyCode::Up) || key.is(Chord::with(KeyCode::Tab, kosmo_tui::Mods::SHIFT)) {
            self.selected = self.selected.checked_sub(1).unwrap_or(last);
        } else if is(KeyCode::Down) || is(KeyCode::Tab) {
            self.selected = if self.selected == last { 0 } else { self.selected + 1 };
        } else if is(KeyCode::Escape) {
            cx.emit(Msg::Resolve(self.refuse()));
        } else if self.writes() {
            return self.words.handle(event, cx);
        } else if is(KeyCode::Enter) {
            cx.emit(Msg::Resolve(self.choose(self.selected)));
        } else if let Some(char) = key.text.filter(|_| !key.mods.ctrl && !key.mods.alt) {
            let number = char.to_digit(10).and_then(|digit| (digit as usize).checked_sub(1));
            let known = number.filter(|index| *index < last).or_else(|| {
                let char = char.to_ascii_lowercase();
                self.choices.iter().position(|choice| choice.key == Some(char))
            });
            match known {
                Some(index) if self.is_multiple() => self.checked[index] ^= true,
                Some(index) => cx.emit(Msg::Resolve(self.choose(index))),
                None if char == ' ' && self.is_multiple() => self.checked[self.selected] ^= true,
                None if number == Some(last) => self.selected = last,
                None if self.is_question() && char != ' ' => {
                    self.selected = last;
                    return self.words.handle(event, cx);
                }
                None => {}
            }
        } else {
            return false;
        }
        true
    }

    /// What it is about: a head and the details, each action on its own.
    fn about(&self) -> (String, Vec<String>, String) {
        let who = if self.asking.agent == AgentId::main() { String::new() } else { format!("{} ", self.asking.agent) };
        match &self.asking.what {
            What::Question(question) => (
                format!("☿ {who}{}", if who.is_empty() { "A question" } else { "asks" }),
                Vec::new(),
                question.text.clone(),
            ),
            What::Approval(request) => {
                let (sign, label) = theme::tool(&request.tool);
                let head = if who.is_empty() {
                    format!("{sign} {label}: may I?")
                } else {
                    format!("{sign} {who}asks: {label}")
                };
                let actions = request.actions.iter().map(|action| match action {
                    // The label says already that something runs.
                    Action::Command { command, reason, .. } => match reason {
                        Some(reason) => format!("{}\nReason: {}", text::visible(command), text::visible(reason)),
                        None => text::visible(command),
                    },
                    action => text::action(action),
                });
                (head, actions.collect(), request.reason.clone())
            }
        }
    }
}

enum Reply {
    Decide(Decision),
    Answer(Option<String>),
}

impl Widget<Msg> for Panel {
    fn kind(&self) -> &'static str {
        "ask"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let columns = cx.columns();
        let plain = TextStyle::default();
        let (head, details, reason) = self.about();
        let mut line = Line::styled(head, cx.part("gold").bold()).truncate(columns, "…");
        if self.more > 0 {
            let more = format!("{} more", self.more);
            line.pad(columns.saturating_sub(more.len()), &plain);
            line.push(Span::new(more, cx.part("dim")));
        }
        let mut lines = vec![line.truncate(columns, "")];

        let mut body: Vec<Line> = Vec::new();
        for detail in details {
            for part in wrap_text(&detail, columns.saturating_sub(2).max(1), &cx.part("bright")) {
                let mut line = Line::blank(2);
                line.append(part);
                body.push(line);
            }
        }
        body.extend(wrap_text(
            &text::visible(&reason),
            columns,
            &if self.is_question() { plain.clone() } else { cx.part("dim") },
        ));
        let hidden = body.len().saturating_sub(LINES);
        if hidden > 0 && !self.open {
            body.truncate(LINES);
            body.push(Line::styled(format!("… {hidden} more lines, Ctrl+O shows them"), cx.part("red")));
        }
        lines.extend(body);
        lines.push(Line::new());
        self.rows = vec![None; lines.len()];

        for (index, choice) in self.choices.iter().enumerate() {
            let selected = index == self.selected;
            let style = if selected { cx.part("gold").bold() } else { plain.clone() };
            let mut line = Line::styled(format!("{} {} ", if selected { "›" } else { " " }, index + 1), style.clone());
            if self.is_multiple() {
                line.push(Span::new(if self.checked[index] { "☑ " } else { "☐ " }, cx.part("green")));
            }
            line.push(Span::new(&choice.label, style));
            let indent = 4;
            let end = choice.key.map(String::from).unwrap_or_default();
            if !choice.description.is_empty() {
                line.push(Span::new(format!("  {}", choice.description), cx.part("dim")));
            }
            let mut parts = line.wrap(columns.saturating_sub(end.len() + 1).max(1)).into_iter();
            let mut first = parts.next().unwrap_or_default();
            first.pad(columns.saturating_sub(end.len()), &plain);
            first.push(Span::new(end, cx.part("faint")));
            lines.push(first);
            for part in parts.take(3) {
                let mut line = Line::blank(indent);
                line.append(part);
                lines.push(line.truncate(columns, "…"));
            }
            self.rows.resize(lines.len(), Some(index));
        }

        let selected = self.writes();
        let label = if self.is_question() { "My answer: " } else { "No, do this instead: " };
        let style = if selected { cx.part("gold").bold() } else { plain };
        let mark = if selected { "›" } else { " " };
        let line = Line::styled(format!("{mark} {} {label}", self.choices.len() + 1), style);
        self.words = std::mem::take(&mut self.words).prompt(line.clone());
        if selected {
            let words = self.words.render(cx);
            cx.shift_cursor(lines.len(), 0);
            lines.extend(words);
        } else {
            lines.push(line);
        }
        self.rows.resize(lines.len(), Some(self.choices.len()));

        let hint = match (self.is_question(), self.is_multiple()) {
            (_, true) => "Space marks · Enter answers · Esc gives no answer",
            (true, _) => "Enter answers · Esc gives no answer",
            (false, _) => "Enter chooses · Esc says no",
        };
        lines.push(Line::styled(hint, cx.part("faint")).truncate(columns, ""));
        self.rows.push(None);
        lines
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<Msg>) -> bool {
        match event {
            Event::Key(key) => self.press(key, event, cx),
            Event::Paste(_) => {
                self.selected = self.choices.len();
                self.words.handle(event, cx)
            }
            Event::Mouse(mouse) if mouse.kind == MouseKind::Press(MouseButton::Left) => {
                let Some(index) = self.rows.get(mouse.row).copied().flatten() else { return false };
                self.selected = index;
                if self.is_multiple() && index < self.choices.len() {
                    self.checked[index] ^= true;
                }
                true
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use kosmo_agent::QuestionOption;
    use kosmo_tui::{Handle, Size, StyleSheet, Ui};

    use super::*;

    fn panel(what: What) -> (Ui<Msg>, Handle<Panel>) {
        let mut ui = Ui::new(StyleSheet::new());
        let asking = Asking { agent: AgentId::new("mira"), id: "1".into(), what };
        let panel = ui.add(ui.root(), Panel::new(asking, 2));
        ui.focus(panel);
        (ui, panel)
    }

    fn approval() -> What {
        What::Approval(ApprovalRequest {
            call_id: "c".into(),
            tool: "bash".into(),
            actions: vec![Action::command("npm install\nnpm test")],
            reason: "It needs the network.".into(),
            session: "commands that start with npm install".into(),
        })
    }

    fn press(ui: &mut Ui<Msg>, keys: &str) -> Vec<Msg> {
        for key in keys.split(' ') {
            let chord: Chord = key.parse().unwrap();
            let mut key = Key::new(chord.code, chord.mods);
            key.text = match chord.code {
                KeyCode::Char(char) => Some(char),
                _ => None,
            };
            ui.handle(&Event::Key(key), Instant::now());
        }
        ui.take_messages()
    }

    fn shown(ui: &mut Ui<Msg>) -> String {
        let frame = ui.frame(Size { columns: 60, rows: 30 }, Instant::now());
        frame.lines.iter().map(|line| line.text().trim_end().to_owned() + "\n").collect()
    }

    fn decided(decision: Decision) -> Vec<Msg> {
        vec![Msg::Resolve(AgentCommand::ResolveApproval { id: "1".into(), decision })]
    }

    #[test]
    fn asks_for_approval() {
        let (mut ui, handle) = panel(approval());
        let text = shown(&mut ui);
        for part in ["mira asks: Bash", "2 more", "npm install\n", "npm test", "needs the network", "2 Yes, for this"] {
            assert!(text.contains(part), "{part} in\n{text}");
        }
        assert_eq!(press(&mut ui, "y"), decided(Decision::Allow));
        assert_eq!(press(&mut ui, "down enter"), decided(Decision::AllowForSession));
        assert_eq!(press(&mut ui, "3"), decided(Decision::Deny { feedback: None }));
        assert_eq!(press(&mut ui, "escape"), decided(Decision::Deny { feedback: None }));
        assert_eq!(press(&mut ui, "x"), []);
        assert_eq!(press(&mut ui, "up up y a enter"), [Msg::Words("ya".into())]);
        let said = ui.get(handle).unwrap().say("use pnpm").unwrap();
        let feedback = Some("use pnpm".to_owned());
        assert_eq!(vec![Msg::Resolve(said)], decided(Decision::Deny { feedback }));
    }

    #[test]
    fn asks_questions() {
        let option = |label: &str| QuestionOption { label: label.into(), description: "it is".into() };
        let answered =
            |text: &str| vec![Msg::Resolve(AgentCommand::Answer { id: "1".into(), answer: Some(Answer(text.into())) })];
        let mut question =
            Question { text: "Which?".into(), options: vec![option("tabs"), option("spaces")], multiple: false };
        let (mut ui, _) = panel(What::Question(question.clone()));
        assert!(shown(&mut ui).contains("› 1 tabs  it is"));
        assert_eq!(press(&mut ui, "2"), answered("spaces"));
        assert_eq!(press(&mut ui, "n o enter"), [Msg::Words("no".into())]);
        question.multiple = true;
        let (mut ui, _) = panel(What::Question(question.clone()));
        assert_eq!(press(&mut ui, "1 down enter"), answered("tabs, spaces"));
        question.options.clear();
        let (mut ui, _) = panel(What::Question(question));
        assert_eq!(press(&mut ui, "1 enter"), [Msg::Words("1".into())]);
    }
}
