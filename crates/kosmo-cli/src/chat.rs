//! A plain chat, line by line. It exists to use the engine until the real
//! interface is there.

use std::{
    collections::VecDeque,
    io::{self, IsTerminal, Write},
    thread,
};

use kosmo_agent::{AgentCommand, AgentEvent, ApprovalRequest, Decision, InputSource, TurnOutcome};
use tokio::sync::mpsc;

use crate::{Session, args::OutputFormat, headless, signals::Signals, text};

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
    chat.prompt();

    while !chat.broken {
        tokio::select! {
            Some(envelope) = session.events.recv() => {
                if envelope.event == AgentEvent::Closed {
                    return 0;
                }
                chat.show(&envelope.event);
            }
            line = lines.recv() => {
                let Some(line) = line else { return 0 };
                let line = line.trim();
                if let Some(id) = chat.questions.pop_front() {
                    session.agent.send(AgentCommand::ResolveApproval { id, decision: decision(line) });
                } else if matches!(line, "/quit" | "/exit") {
                    return 0;
                } else if line.is_empty() {
                    chat.prompt();
                } else {
                    session.agent.submit(line, InputSource::Terminal);
                }
            }
            code = signals.next() => {
                if code != crate::signals::INTERRUPTED || !session.agent.is_busy() {
                    chat.end_line();
                    return code;
                }
                session.agent.send(AgentCommand::Interrupt);
            }
        }
    }
    1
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
    /// Approvals that wait for an answer.
    questions: VecDeque<String>,
    summary: String,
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
            questions: VecDeque::new(),
            summary: String::new(),
            broken: false,
        }
    }

    fn show(&mut self, event: &AgentEvent) {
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
            AgentEvent::ApprovalRequested { id, request } => self.ask(id, request),
            // An interrupted question gets no answer.
            AgentEvent::ApprovalResolved { id, .. } => self.questions.retain(|question| question != id),
            AgentEvent::UsageChanged { total, cost, .. } => self.summary = text::usage(total, *cost),
            AgentEvent::Warning { text } => self.say(RED, &text::visible(text)),
            AgentEvent::TurnFinished { outcome } => {
                self.questions.clear();
                match outcome {
                    TurnOutcome::Completed => {}
                    TurnOutcome::Interrupted => self.say(RED, "Interrupted."),
                    TurnOutcome::Failed { error } => self.say(RED, &text::visible(error)),
                }
                let summary = std::mem::take(&mut self.summary);
                if !summary.is_empty() {
                    self.say(DIM, &summary);
                }
                self.prompt();
            }
            _ => {}
        }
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

    fn ask(&mut self, id: &str, request: &ApprovalRequest) {
        self.questions.push_back(id.to_owned());
        for action in &request.actions {
            self.say(BOLD, &text::action(action));
        }
        self.say("", &request.reason);
        self.write("", "Allow? [y]es, [a]lways this session, [N]o, or say what to do instead: ");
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
