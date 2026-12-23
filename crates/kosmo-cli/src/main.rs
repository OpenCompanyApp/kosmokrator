//! `kosmo`: chat in the terminal, or one task without interaction.

mod acp;
mod args;
mod chat;
mod commands;
mod config;
mod headless;
mod import;
mod provider;
mod servers;
mod session;
mod settings;
mod signals;
mod text;
mod trust;
mod ui;
mod update;

use std::{
    env,
    io::{self, BufRead, IsTerminal, Read},
    os::unix::process::CommandExt,
    process,
    sync::mpsc,
    thread,
    time::Duration,
};

use clap::Parser;
use kosmo_agent::Approvals;
use kosmo_swarm::Recipes;

use crate::{
    args::{Args, OutputFormat},
    ui::{Exit, Options},
};

fn main() {
    // Commands run in this same program, which then only prepares the sandbox.
    kosmo_guard::run_helper();

    let mut args = Args::parse();
    if let Some(command) = args.command.take() {
        let code = commands::run(command).map_or_else(|error| headless::fail(OutputFormat::Text, &error, 1), |()| 0);
        process::exit(code);
    }
    let exit = match tokio::runtime::Runtime::new() {
        Ok(runtime) => {
            let exit = runtime.block_on(run(&mut args));
            // Gives cancelled commands a moment to stop, but doesn't wait for
            // the thread that may still be reading the terminal.
            runtime.shutdown_timeout(Duration::from_millis(100));
            exit
        }
        Err(error) => {
            eprintln!("Error: KosmoKrator could not start: {error}.");
            Exit::Code(1)
        }
    };
    process::exit(match exit {
        Exit::Code(code) => code,
        Exit::Restart { session, model, effort } => restart(&args.again(session.as_deref(), &model, &effort)),
    });
}

/// Becomes a new process, so that nothing of the old session is left. Only returns when that fails.
fn restart(arguments: &[String]) -> i32 {
    // After an update this program's file is another one.
    let program = env::current_exe().ok().filter(|program| program.exists());
    let program = program.or_else(|| env::args_os().next().map(Into::into)).unwrap_or_else(|| "kosmo".into());
    let error = process::Command::new(program).args(arguments).exec();
    eprintln!("Error: KosmoKrator could not start again: {error}.");
    1
}

async fn run(args: &mut Args) -> Exit {
    let format = args.output_format;
    let started = args.modernize().and_then(|notices| {
        let task = task(args)?;
        let approvals = if task.is_some() { Approvals::Refuse } else { Approvals::Ask };
        let mut session = session::start(args, approvals)?;
        session.notices.splice(0..0, notices);
        let task = task.map(|task| with_recipe(&session.recipes, task)).transpose()?;
        Ok((task, session))
    });
    let (task, mut session) = match started {
        Ok(started) => started,
        Err(error) => return Exit::Code(headless::fail(format, &error, 1)),
    };
    if let Some(task) = task {
        return Exit::Code(headless::run(session, task, format, args.timeout.map(Duration::from_secs)).await);
    }
    let dumb = env::var("TERM").is_ok_and(|term| term == "dumb");
    if args.plain || dumb || !kosmo_tui::Tty::is_available() {
        if let Some(problem) = session.workshop.choice().problem() {
            return Exit::Code(headless::fail(format, &problem, 1));
        }
        return Exit::Code(chat::run(session).await);
    }
    session.notices.extend(update::notice(&session.workshop.folders, &session.workshop.config()));
    let inline = args.inline || session.workshop.config().switch("ui.fullscreen") == Some(false);
    let options = Options { inline, motion: !args.no_animation };
    match ui::run(session, options).await {
        Ok(exit) => exit,
        Err(error) => Exit::Code(headless::fail(format, &error, 1)),
    }
}

/// What a task like `:review src` stands for. A name nobody knows is ordinary text.
fn with_recipe(recipes: &Recipes, task: String) -> Result<String, String> {
    let Some(line) = task.strip_prefix(':') else { return Ok(task) };
    let (name, words) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    recipes.get(name).map_or(Ok(task.clone()), |recipe| recipe.prompt(words.trim()))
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
    let piped = piped(given.is_some()).map_err(|error| format!("Can't read the input: {error}."))?;
    let piped = Some(piped.trim().to_owned()).filter(|text| !text.is_empty());
    match (given, piped) {
        (Some(given), Some(piped)) => Ok(Some(format!("{given}\n\n{piped}"))),
        (None, None) => Err("There is no task. Give one as an argument or through a pipe.".to_owned()),
        (given, piped) => Ok(given.or(piped)),
    }
}

/// Reads what comes through the pipe. Programs that start others often leave an
/// input open that never gets anything, so when it is `optional` this only waits
/// for its beginning for a moment.
fn piped(optional: bool) -> io::Result<String> {
    const PATIENCE: Duration = Duration::from_secs(3);
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let begun = stdin.fill_buf().map(|_| String::new());
        let _ = sender.send(begun);
        let mut text = String::new();
        let _ = sender.send(stdin.read_to_string(&mut text).map(|_| text));
    });
    if optional {
        match receiver.recv_timeout(PATIENCE) {
            Ok(begun) => drop(begun?),
            Err(_) => {
                eprintln!("Nothing came through the pipe, so the task starts without it.");
                return Ok(String::new());
            }
        }
    } else {
        receiver.recv().map_err(io::Error::other)??;
    }
    receiver.recv().map_err(io::Error::other)?
}
