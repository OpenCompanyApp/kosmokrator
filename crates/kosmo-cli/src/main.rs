//! `kosmo`: chat in the terminal, or one task without interaction.

mod args;
mod chat;
mod commands;
mod config;
mod headless;
mod provider;
mod session;
mod signals;
mod text;
mod trust;

use std::{
    io::{self, BufRead, IsTerminal, Read},
    process,
    sync::mpsc,
    thread,
    time::Duration,
};

use clap::Parser;
use kosmo_agent::Approvals;

use crate::args::{Args, OutputFormat};

fn main() {
    // Commands run in this same program, which then only prepares the sandbox.
    kosmo_guard::run_helper();

    let mut args = Args::parse();
    if let Some(command) = args.command.take() {
        let code = commands::run(command).map_or_else(|error| headless::fail(OutputFormat::Text, &error, 1), |()| 0);
        process::exit(code);
    }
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

async fn run(mut args: Args) -> i32 {
    let format = args.output_format;
    let started = args.modernize().and_then(|notices| {
        let task = task(&args)?;
        let approvals = if task.is_some() { Approvals::Refuse } else { Approvals::Ask };
        let mut session = session::start(&args, approvals)?;
        session.notices.splice(0..0, notices);
        Ok((task, session))
    });
    match started {
        Ok((Some(task), session)) => headless::run(session, task, format, args.timeout.map(Duration::from_secs)).await,
        Ok((None, session)) => chat::run(session).await,
        Err(error) => headless::fail(format, &error, 1),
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
