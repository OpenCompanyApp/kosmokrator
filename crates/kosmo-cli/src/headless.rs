//! One task without interaction.

use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

use kosmo_agent::{AgentCommand, AgentEvent, InputSource, TurnOutcome};
use kosmo_llm::Message;
use serde_json::{Value, json};

use crate::{
    args::OutputFormat,
    session::Session,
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

pub async fn run(mut session: Session, task: String, format: OutputFormat, limit: Option<Duration>) -> i32 {
    let started = Instant::now();
    for notice in &session.notices {
        eprintln!("{notice}");
    }
    let mut signals = match Signals::listen() {
        Ok(signals) => signals,
        Err(error) => return fail(format, &format!("Can't listen for signals: {error}."), 1),
    };
    let mut report = Report::default();
    let mut stopped_by = None;
    let mut out_of_time = false;
    let time_is_up = async {
        match limit {
            Some(limit) => tokio::time::sleep(limit).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(time_is_up);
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
            () = &mut time_is_up, if !out_of_time => {
                out_of_time = true;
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

    let (error, code) = match outcome {
        TurnOutcome::Completed => {
            let printed = match format {
                OutputFormat::Text => print(&report.text),
                _ => print_json(format, &report.result(&session, started)),
            };
            return i32::from(printed.is_err());
        }
        TurnOutcome::Interrupted => match (stopped_by, limit) {
            (None, Some(limit)) => (format!("Stopped after {} s, the time limit for this task.", limit.as_secs()), 1),
            (code, _) => ("Interrupted.".to_owned(), code.unwrap_or(INTERRUPTED)),
        },
        TurnOutcome::Failed { error } => (error, 1),
    };
    if format == OutputFormat::Text {
        return fail(format, &error, code);
    }
    // What was done before it went wrong still counts.
    let mut result = report.result(&session, started);
    for (name, value) in [("type", json!("error")), ("error", json!(error)), ("exit_code", json!(code))] {
        result[name] = value;
    }
    let _ = print_json(format, &result);
    code
}

/// Reports a problem in the chosen format and returns the exit code.
pub fn fail(format: OutputFormat, error: &str, code: i32) -> i32 {
    let body = json!({"type": "error", "error": error, "exit_code": code});
    let _ = match format {
        OutputFormat::Text => writeln!(io::stderr(), "Error: {error}"),
        _ => print_json(format, &body),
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

    fn result(&self, session: &Session, started: Instant) -> Value {
        json!({
            "type": "result",
            "text": self.text,
            "session": session.id,
            "model": session.model,
            "duration_ms": started.elapsed().as_millis() as u64,
            "turns": self.turns,
            "usage": {"tokens_in": self.tokens_in, "tokens_out": self.tokens_out},
            "cost": self.cost,
            "errors": self.errors,
            "tool_calls": self.tool_calls,
        })
    }
}

fn print_json(format: OutputFormat, value: &Value) -> io::Result<()> {
    match format {
        OutputFormat::StreamJson => print(&value.to_string()),
        _ => print(&serde_json::to_string_pretty(value).unwrap_or_default()),
    }
}

fn print(text: &str) -> io::Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "{text}")?;
    output.flush()
}
