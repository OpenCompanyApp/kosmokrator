//! One task without interaction.

use std::{
    io::{self, Write},
    time::Instant,
};

use kosmo_agent::{AgentCommand, AgentEvent, InputSource, TurnOutcome};
use kosmo_llm::Message;
use serde_json::{Value, json};

use crate::{
    Session,
    args::OutputFormat,
    signals::{INTERRUPTED, Signals},
};

/// What happened so far, for the report at the end.
#[derive(Default)]
struct Report {
    text: String,
    turns: u32,
    tokens_in: u64,
    tokens_out: u64,
    cost: Option<f64>,
    tool_calls: Vec<Value>,
    errors: Vec<String>,
}

pub async fn run(mut session: Session, task: String, format: OutputFormat) -> i32 {
    let started = Instant::now();
    let mut signals = match Signals::listen() {
        Ok(signals) => signals,
        Err(error) => return fail(format, &format!("Can't listen for signals: {error}."), 1),
    };
    let mut report = Report::default();
    let mut stopped_by = None;
    session.agent.submit(task, InputSource::Headless);

    let outcome = loop {
        let envelope = tokio::select! {
            envelope = session.events.recv() => envelope,
            code = signals.next() => {
                if stopped_by.replace(code).is_some() {
                    return code;
                }
                session.agent.send(AgentCommand::Interrupt);
                continue;
            }
        };
        let Some(envelope) = envelope else {
            break TurnOutcome::Failed { error: "The agent stopped unexpectedly.".to_owned() };
        };
        // Nobody reads the output any more, so there is no point in going on.
        if format == OutputFormat::StreamJson && print(&json!(&*envelope).to_string()).is_err() {
            return 1;
        }
        report.add(&envelope.event);
        match &envelope.event {
            AgentEvent::Retrying { delay_ms, reason, .. } if format != OutputFormat::StreamJson => {
                eprintln!("Trying again in {} s: {reason}", delay_ms.div_ceil(1000));
            }
            AgentEvent::Warning { text } if format != OutputFormat::StreamJson => eprintln!("{text}"),
            AgentEvent::TurnFinished { outcome } => break outcome.clone(),
            _ => {}
        }
    };

    let error = match outcome {
        TurnOutcome::Completed => {
            let printed = match format {
                OutputFormat::Text => print(&report.text),
                OutputFormat::Json => print(&pretty(&report.result(&session.model, started))),
                OutputFormat::StreamJson => print(&report.result(&session.model, started).to_string()),
            };
            return i32::from(printed.is_err());
        }
        TurnOutcome::Interrupted => return fail(format, "Interrupted.", stopped_by.unwrap_or(INTERRUPTED)),
        TurnOutcome::Failed { error } => error,
    };
    fail(format, &error, 1)
}

/// Reports a problem in the chosen format and returns the exit code.
pub fn fail(format: OutputFormat, error: &str, code: i32) -> i32 {
    let body = json!({"type": "error", "error": error, "exit_code": code});
    let _ = match format {
        OutputFormat::Text => writeln!(io::stderr(), "Error: {error}"),
        OutputFormat::Json => print(&pretty(&body)),
        OutputFormat::StreamJson => print(&body.to_string()),
    };
    code
}

impl Report {
    fn add(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::Appended { message: Message::Assistant(message), .. } => {
                self.turns += 1;
                self.text.clone_from(&message.text);
            }
            AgentEvent::UsageChanged { total, cost, .. } => {
                self.tokens_in = total.input;
                self.tokens_out = total.output;
                self.cost = *cost;
            }
            AgentEvent::ToolFinished { name, is_error, duration_ms, output, .. } => {
                self.tool_calls.push(json!({"name": name, "success": !is_error, "duration_ms": duration_ms}));
                if *is_error {
                    self.errors.push(format!("{name}: {output}"));
                }
            }
            _ => {}
        }
    }

    fn result(&self, model: &str, started: Instant) -> Value {
        json!({
            "type": "result",
            "text": self.text,
            "model": model,
            "duration_ms": started.elapsed().as_millis() as u64,
            "turns": self.turns,
            "usage": {"tokens_in": self.tokens_in, "tokens_out": self.tokens_out},
            "cost": self.cost,
            "errors": self.errors,
            "tool_calls": self.tool_calls,
        })
    }
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn print(text: &str) -> io::Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "{text}")?;
    output.flush()
}
