//! A plain chat, line by line. It exists to use the engine until the real
//! interface is there.

use std::{
    collections::VecDeque,
    io::{self, IsTerminal, Write},
    thread,
};

use kosmo_agent::{
    AgentCommand, AgentEvent, AgentId, AgentState, Answer, ApprovalRequest, Decision, Goal, GoalStatus, InputSource,
    Question, TaskStatus, TurnOutcome,
};
use tokio::sync::mpsc;

use crate::{
    args::OutputFormat,
    headless,
    session::Session,
    signals::Signals,
    text::{self, Spent},
};

const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[31m";

pub async fn run(mut session: Session) -> i32 {
    let mut signals = match Signals::listen() {
        Ok(signals) => signals,
        Err(error) => return headless::fail(OutputFormat::Text, &format!("Can't listen for signals: {error}."), 1),
    };
    let mut lines = read_lines();
    let mut chat = Chat::new();
    chat.say(BOLD, &format!("KosmoKrator {}", env!("CARGO_PKG_VERSION")));
    chat.say(DIM, &format!("{} · /quit to leave, Ctrl-C to interrupt", session.model));
    if session.earlier_messages > 0 {
        chat.say(DIM, &format!("Going on with a session of {} messages.", session.earlier_messages));
    }
    for notice in &session.notices {
        chat.say(DIM, &text::visible(notice));
    }
    chat.prompt();

    while !chat.broken {
        tokio::select! {
            Some(envelope) = session.events.recv() => {
                if envelope.agent == *session.agent.id() {
                    chat.show(&envelope.event);
                } else {
                    chat.show_other(&envelope.agent, &envelope.event);
                }
            }
            line = lines.recv() => {
                let Some(line) = line else { return 0 };
                let line = line.trim();
                if let Some(waiting) = chat.waiting.pop_front() {
                    if let Some(agent) = session.swarm.handle(&waiting.agent) {
                        agent.send(waiting.what.resolve(line));
                    }
                } else if matches!(line, "/quit" | "/exit") {
                    return 0;
                } else {
                    chat.command(&session, line);
                }
            }
            code = signals.next() => {
                if code == crate::signals::INTERRUPTED && session.agent.is_busy() {
                    session.agent.send(AgentCommand::Interrupt);
                } else if code == crate::signals::INTERRUPTED && session.swarm.is_active() {
                    session.swarm.stop_all();
                    chat.say(RED, "The agents were stopped.");
                    chat.prompt();
                } else {
                    chat.end_line();
                    return code;
                }
            }
        }
    }
    1
}

/// Something an agent waits for.
struct Waiting {
    agent: AgentId,
    what: Awaited,
}

enum Awaited {
    Approval { id: String },
    Answer { id: String, question: Question },
}

impl Awaited {
    fn id(&self) -> &str {
        match self {
            Self::Approval { id } | Self::Answer { id, .. } => id,
        }
    }

    fn resolve(self, line: &str) -> AgentCommand {
        match self {
            Self::Approval { id } => AgentCommand::ResolveApproval { id, decision: decision(line) },
            Self::Answer { id, question } => {
                let answer = (!line.is_empty()).then(|| Answer(chosen(&question, line)));
                AgentCommand::Answer { id, answer }
            }
        }
    }
}

/// Turns numbers into the options they stand for.
fn chosen(question: &Question, line: &str) -> String {
    let numbers = line.split([',', ' ']).filter(|part| !part.is_empty());
    let options: Option<Vec<&str>> = numbers
        .map(|number| Some(question.options.get(number.parse::<usize>().ok()?.checked_sub(1)?)?.label.as_str()))
        .collect();
    match options {
        Some(options) if options.len() == 1 || (question.multiple && !options.is_empty()) => options.join(", "),
        _ => line.to_owned(),
    }
}

fn decision(answer: &str) -> Decision {
    match answer.to_lowercase().as_str() {
        "y" | "yes" => Decision::Allow,
        "a" | "always" => Decision::AllowForSession,
        "" | "n" | "no" => Decision::Deny { feedback: None },
        _ => Decision::Deny { feedback: Some(answer.to_owned()) },
    }
}

/// Reads the terminal on a thread of its own, because reading can't be cancelled.
fn read_lines() -> mpsc::UnboundedReceiver<String> {
    let (sender, receiver) = mpsc::unbounded_channel();
    thread::spawn(move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    receiver
}

struct Chat {
    color: bool,
    /// Whether the cursor is in the middle of a line.
    in_line: bool,
    in_reasoning: bool,
    waiting: VecDeque<Waiting>,
    spent: Spent,
    /// The terminal is gone.
    broken: bool,
}

impl Chat {
    fn new() -> Self {
        let color = io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
        Self {
            color,
            in_line: false,
            in_reasoning: false,
            waiting: VecDeque::new(),
            spent: Spent::default(),
            broken: false,
        }
    }

    /// Does what a line of the user says.
    fn command(&mut self, session: &Session, line: &str) {
        let (name, words) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let words = words.trim();
        match name {
            "" => self.prompt(),
            "/compact" => session.agent.send(AgentCommand::Compact),
            "/goal" => {
                let goal = (!words.is_empty()).then(|| words.to_owned());
                session.agent.send(AgentCommand::SetGoal(goal));
            }
            "/agents" => {
                let members = session.swarm.members();
                if members.is_empty() {
                    self.say(DIM, "There are no agents.");
                }
                for info in members {
                    let latest = text::one_line(&info.latest, 60);
                    let line =
                        format!("{} ({}): {} {} {latest}", info.id, info.brief.role, info.state.name(), info.detail);
                    self.say("", &text::visible(&line));
                }
                self.prompt();
            }
            "/stop" if words.is_empty() => session.swarm.stop_all(),
            "/stop" => session.swarm.stop(&AgentId::new(words)),
            _ if name.starts_with(':') => {
                match session.recipes.get(&name[1..]).map(|recipe| (recipe, recipe.prompt(words))) {
                    Some((recipe, Ok(prompt))) => {
                        if let (Some(emblem), Some(title)) = (&recipe.emblem, &recipe.title) {
                            self.say(BOLD, &text::visible(&format!("{emblem} {title}")));
                        }
                        session.agent.submit(prompt, InputSource::Terminal);
                    }
                    Some((_, Err(problem))) => {
                        self.say(RED, &problem);
                        self.prompt();
                    }
                    None => session.agent.submit(line, InputSource::Terminal),
                }
            }
            _ => session.agent.submit(line, InputSource::Terminal),
        }
    }

    /// Of agents that work for the main agent, only the outline.
    fn show_other(&mut self, agent: &AgentId, event: &AgentEvent) {
        match event {
            AgentEvent::Spawned { brief } => {
                self.say(DIM, &format!("  ◇ {agent} ({}): {}", brief.role, text::one_line(&brief.task, 80)));
            }
            AgentEvent::Reported { report } => {
                let mark = if report.state == AgentState::Done { "◆" } else { "✗" };
                let result = text::one_line(&report.text, 80);
                self.say(DIM, &format!("  {mark} {agent} {}: {result}", report.state.name()));
            }
            AgentEvent::ApprovalRequested { id, request } => {
                self.say(BOLD, &format!("{agent} asks:"));
                self.ask(agent, id, request);
            }
            AgentEvent::ApprovalResolved { id, .. } => self.forget(agent, id),
            AgentEvent::UsageChanged { total, cost, .. } => self.spent.set(agent, *total, *cost),
            AgentEvent::Warning { text } => self.say(RED, &text::visible(text)),
            // Its questions ended with its turn.
            AgentEvent::TurnFinished { .. } => self.waiting.retain(|waiting| waiting.agent != *agent),
            _ => {}
        }
    }

    fn forget(&mut self, agent: &AgentId, id: &str) {
        self.waiting.retain(|waiting| waiting.agent != *agent || waiting.what.id() != id);
    }

    fn show(&mut self, event: &AgentEvent) {
        let main = AgentId::main();
        match event {
            AgentEvent::ReasoningDelta { text } => {
                self.in_reasoning = true;
                self.write(DIM, &text::visible(text));
            }
            AgentEvent::TextDelta { text } => {
                if self.in_reasoning {
                    self.end_line();
                }
                self.write("", &text::visible(text));
            }
            AgentEvent::Retrying { delay_ms, reason, .. } => {
                self.say(RED, &format!("Trying again in {} s: {}", delay_ms.div_ceil(1000), text::visible(reason)));
            }
            AgentEvent::ToolStarted { name, arguments, .. } => {
                let detail = ["command", "path"].iter().find_map(|key| arguments[key].as_str()).unwrap_or_default();
                self.say(BOLD, &format!("› {} {}", text::visible(name), text::one_line(detail, 100)));
            }
            AgentEvent::ToolFinished { output, is_error, .. } => self.output(output, *is_error),
            AgentEvent::ApprovalRequested { id, request } => self.ask(&main, id, request),
            AgentEvent::QuestionAsked { id, question } => self.question(id, question),
            // An interrupted question gets no answer.
            AgentEvent::ApprovalResolved { id, .. } | AgentEvent::QuestionAnswered { id, .. } => {
                self.forget(&main, id);
            }
            AgentEvent::TasksChanged { tasks } => {
                for task in tasks {
                    let mark = match task.status {
                        TaskStatus::Pending => "☐",
                        TaskStatus::InProgress => "▸",
                        TaskStatus::Completed => "☑",
                        TaskStatus::Cancelled => "☒",
                    };
                    self.say("", &format!("  {mark} {}", text::one_line(&task.title, 100)));
                }
            }
            AgentEvent::Compacting => self.say(DIM, "Summarizing the conversation…"),
            AgentEvent::UsageChanged { total, cost, .. } => self.spent.set(&main, *total, *cost),
            AgentEvent::GoalChanged { goal } => self.goal(goal.as_ref()),
            AgentEvent::Warning { text } => self.say(RED, &text::visible(text)),
            AgentEvent::TurnFinished { outcome } => {
                self.waiting.retain(|waiting| waiting.agent != main);
                match outcome {
                    TurnOutcome::Completed => {}
                    TurnOutcome::Interrupted => self.say(RED, "Interrupted."),
                    TurnOutcome::Failed { error } => self.say(RED, &text::visible(error)),
                }
                let (usage, cost) = self.spent.total();
                self.say(DIM, &text::usage(&usage, cost));
                self.prompt();
            }
            _ => {}
        }
    }

    fn goal(&mut self, goal: Option<&Goal>) {
        let text = match goal {
            None => "The goal is gone.",
            Some(goal) => match goal.status {
                GoalStatus::Active => "Working towards the goal.",
                GoalStatus::Paused => "The goal waits. Set it again to go on.",
                GoalStatus::Reached => "The goal is reached.",
                GoalStatus::Blocked => "The goal needs you.",
            },
        };
        self.say(BOLD, text);
    }

    fn output(&mut self, output: &str, is_error: bool) {
        const LINES: usize = 5;
        let all: Vec<&str> = output.lines().collect();
        let skipped = all.len().saturating_sub(LINES);
        if skipped > 0 {
            self.say(DIM, &format!("  … {skipped} more lines"));
        }
        for line in &all[skipped..] {
            self.say(if is_error { RED } else { DIM }, &format!("  {}", text::one_line(line, 160)));
        }
    }

    fn ask(&mut self, agent: &AgentId, id: &str, request: &ApprovalRequest) {
        self.waiting.push_back(Waiting { agent: agent.clone(), what: Awaited::Approval { id: id.to_owned() } });
        for action in &request.actions {
            self.say(BOLD, &text::action(action));
        }
        self.say("", &text::visible(&request.reason));
        let always = format!("[a]lways this session: {}", text::one_line(&request.session, 100));
        self.write("", &format!("Allow? [y]es, {always}, [N]o, or say what to do instead: "));
        self.in_line = false;
    }

    fn question(&mut self, id: &str, question: &Question) {
        self.say(BOLD, &text::visible(&question.text));
        for (index, option) in question.options.iter().enumerate() {
            let detail =
                if option.description.is_empty() { String::new() } else { format!(": {}", option.description) };
            self.say("", &format!("  {}. {}{}", index + 1, text::visible(&option.label), text::visible(&detail)));
        }
        let hint = match (question.options.is_empty(), question.multiple) {
            (true, _) => "Your answer: ",
            (false, false) => "A number, or your own answer: ",
            (false, true) => "Numbers, or your own answer: ",
        };
        let what = Awaited::Answer { id: id.to_owned(), question: question.clone() };
        self.waiting.push_back(Waiting { agent: AgentId::main(), what });
        self.write("", hint);
        self.in_line = false;
    }

    fn prompt(&mut self) {
        self.end_line();
        self.write(BOLD, "\n❯ ");
        // The user's Enter ends this line.
        self.in_line = false;
    }

    fn end_line(&mut self) {
        self.in_reasoning = false;
        if self.in_line {
            self.write("", "\n");
        }
    }

    fn say(&mut self, style: &str, text: &str) {
        self.end_line();
        self.write(style, text);
        self.end_line();
    }

    fn write(&mut self, style: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut output = io::stdout().lock();
        let written = if self.color && !style.is_empty() {
            write!(output, "{style}{text}\x1b[0m")
        } else {
            write!(output, "{text}")
        };
        self.broken |= written.and_then(|()| output.flush()).is_err();
        self.in_line = !text.ends_with('\n');
    }
}

#[cfg(test)]
mod tests {
    use kosmo_agent::QuestionOption;

    use super::*;

    #[test]
    fn numbers_choose_options() {
        let option = |label: &str| QuestionOption { label: label.to_owned(), description: String::new() };
        let mut question =
            Question { text: String::new(), options: vec![option("tabs"), option("spaces")], multiple: false };
        assert_eq!(chosen(&question, "2"), "spaces");
        assert_eq!(chosen(&question, "3"), "3");
        assert_eq!(chosen(&question, "1 2"), "1 2");
        assert_eq!(chosen(&question, "2 of each"), "2 of each");
        question.multiple = true;
        assert_eq!(chosen(&question, "1, 2"), "tabs, spaces");
    }
}
