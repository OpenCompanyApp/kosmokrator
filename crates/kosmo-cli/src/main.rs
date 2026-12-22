//! `kosmo`: chat in the terminal, or one task without interaction.

mod args;
mod chat;
mod gate;
mod headless;
mod provider;
mod signals;
mod text;

use std::{
    env,
    io::{self, IsTerminal, Read},
    path::PathBuf,
    process,
    sync::Arc,
    time::Duration,
};

use clap::Parser;
use kosmo_agent::{
    Agent, AgentConfig, AgentHandle, AgentId, Approvals, Envelope, EventBus, ModelChoice, Tool, ToolSet, prompt,
};
use kosmo_llm::{RetryPolicy, Usage};
use kosmo_tools::{Bash, FileRead};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::args::{Args, OutputFormat};

/// A session with one agent, ready for its first message.
struct Session {
    agent: AgentHandle,
    events: UnboundedReceiver<Arc<Envelope>>,
    /// Provider and model, to show and to report.
    model: String,
}

fn main() {
    let args = Args::parse();
    let code = match tokio::runtime::Runtime::new() {
        Ok(runtime) => {
            let code = runtime.block_on(run(args));
            // Gives cancelled commands a moment to stop, but doesn't wait for
            // the thread that may still be reading the terminal.
            runtime.shutdown_timeout(Duration::from_millis(100));
            code
        }
        Err(error) => {
            eprintln!("Error: KosmoKrator could not start: {error}.");
            1
        }
    };
    process::exit(code);
}

async fn run(args: Args) -> i32 {
    let format = args.output_format;
    let task = match task(&args) {
        Ok(task) => task,
        Err(error) => return headless::fail(format, &error, 1),
    };
    let approvals = if task.is_some() { Approvals::Refuse } else { Approvals::Ask };
    let session = match start(&args, approvals) {
        Ok(session) => session,
        Err(error) => return headless::fail(format, &error, 1),
    };
    match task {
        Some(task) => headless::run(session, task, format).await,
        None => chat::run(session).await,
    }
}

/// The task for headless mode, or `None` for a chat.
fn task(args: &Args) -> Result<Option<String>, String> {
    let given = args.prompt.clone().filter(|prompt| !prompt.trim().is_empty());
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return match given {
            None if args.print || args.output_format != OutputFormat::Text => {
                Err("There is no task. Give one as an argument.".to_owned())
            }
            given => Ok(given),
        };
    }
    let mut piped = String::new();
    stdin.lock().read_to_string(&mut piped).map_err(|error| format!("Can't read the input: {error}."))?;
    let piped = Some(piped.trim().to_owned()).filter(|text| !text.is_empty());
    match (given, piped) {
        (Some(given), Some(piped)) => Ok(Some(format!("{given}\n\n{piped}"))),
        (None, None) => Err("There is no task. Give one as an argument or through a pipe.".to_owned()),
        (given, piped) => Ok(given.or(piped)),
    }
}

fn start(args: &Args, approvals: Approvals) -> Result<Session, String> {
    let directory = env::current_dir()
        .and_then(|directory| directory.canonicalize())
        .map_err(|error| format!("Can't use the current folder: {error}."))?;
    let user_folder = user_folder()?;

    let choice = provider::choose(args.provider.as_deref(), args.model.as_deref(), |name| env::var(name).ok())?;
    let model = format!("{} · {}", choice.provider.label, choice.model.label());
    let client = provider::connect(&choice)?;

    let system = match &args.system_prompt {
        Some(system) => system.clone(),
        None => prompt::build(&prompt::Environment {
            directory: directory.clone(),
            user_folder: Some(user_folder.clone()),
            today: jiff::ZonedDateTime::now().date().to_string(),
        }),
    };
    let system = match &args.append_system_prompt {
        Some(more) => format!("{system}\n\n{more}"),
        None => system,
    };

    let bus = EventBus::default();
    let events = bus.subscribe();
    let tools: [Arc<dyn Tool>; 2] = [Arc::new(FileRead), Arc::new(Bash::new(user_folder.join("data/outputs")))];
    let config = AgentConfig {
        id: AgentId::main(),
        system,
        model: ModelChoice {
            client,
            model: choice.model,
            effort: args.effort,
            max_tokens: None,
            temperature: None,
            retry: RetryPolicy { max_attempts: None },
        },
        tools: ToolSet::new(tools),
        gate: gate::choose(args.access(), &directory),
        approvals,
        directory,
        messages: Vec::new(),
        usage: Usage::default(),
    };
    Ok(Session { agent: Agent::spawn(config, bus), events, model })
}

fn user_folder() -> Result<PathBuf, String> {
    let home = env::home_dir().filter(|home| home.is_absolute());
    Ok(home.ok_or("The home folder is unknown. Set HOME.")?.join(".kosmo"))
}
