use std::{
    io,
    os::{fd::OwnedFd, unix::process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::Duration,
};

use async_trait::async_trait;
use kosmo_agent::{Action, Tool, ToolContext, ToolError, ToolOutput, parse_arguments};
use kosmo_llm::ToolSpec;
use rustix::process::{Pid, Signal, kill_process_group};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::AsyncReadExt,
    net::unix::pipe,
    process::{Child, Command},
    time::{Instant, MissedTickBehavior, interval, sleep_until, timeout},
};

use crate::capture::Capture;

const DEFAULT_SECONDS: u64 = 120;
const MAX_SECONDS: u64 = 7200;
/// How long a stopped command gets to clean up, for example git's lock files.
const GRACE: Duration = Duration::from_secs(2);

/// Runs shell commands.
pub struct Bash {
    outputs: PathBuf,
}

impl Bash {
    /// Output that is too long for the model is kept in the `outputs` folder.
    pub fn new(outputs: impl Into<PathBuf>) -> Self {
        Self { outputs: outputs.into() }
    }
}

#[derive(Deserialize)]
struct Arguments {
    command: String,
    timeout: Option<u64>,
}

#[async_trait]
impl Tool for Bash {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "bash".to_owned(),
            description: format!(
                "Runs a command with bash in the working folder and returns its output. Every call starts a new \
                 shell, so `cd` and variables don't carry over. There is no terminal and no input: use \
                 non-interactive options. The command is stopped after {DEFAULT_SECONDS} seconds unless you set a \
                 longer timeout, and anything it leaves running in the background is stopped when it ends."
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The command to run"},
                    "timeout": {
                        "type": "integer", "minimum": 1, "maximum": MAX_SECONDS,
                        "description": "Seconds before the command is stopped",
                    },
                },
                "required": ["command"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let Arguments { command, .. } = parse_arguments(arguments)?;
        if command.trim().is_empty() {
            return Err("The command is empty.".into());
        }
        Ok(vec![Action::Command { command }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let Arguments { command, timeout } = parse_arguments(&arguments)?;
        let seconds = timeout.unwrap_or(DEFAULT_SECONDS).clamp(1, MAX_SECONDS);
        let failed = |error: io::Error| ToolError(format!("The command could not be started: {error}."));
        let (mut running, mut output) = start(&command, &context.directory).map_err(failed)?;

        let mut capture = Capture::new(&self.outputs);
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let mut refresh = interval(Duration::from_millis(200));
        refresh.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut changed = false;
        let mut open = true;
        let mut buffer = vec![0; 16 * 1024];
        let status = loop {
            tokio::select! {
                biased;
                () = sleep_until(deadline) => break None,
                read = output.read(&mut buffer), if open => match read {
                    Ok(0) | Err(_) => open = false,
                    Ok(count) => {
                        capture.push(&buffer[..count]);
                        changed = true;
                    }
                },
                status = running.child().wait() => break Some(status.map_err(failed)?),
                _ = refresh.tick(), if changed => {
                    context.progress(capture.latest(10));
                    changed = false;
                }
            }
        };
        running.stop().await;
        // Everything that could write is gone, so this only empties the pipe.
        while open && let Ok(Ok(count @ 1..)) = tokio::time::timeout(GRACE, output.read(&mut buffer)).await {
            capture.push(&buffer[..count]);
        }

        let mut text = capture.finish();
        let problem = match status {
            Some(status) => describe(status),
            None => Some(format!("Stopped after {seconds} seconds. Set a longer timeout if it needs more time.")),
        };
        if text.is_empty() && problem.is_none() {
            text.push_str("(No output.)");
        }
        if let Some(problem) = &problem {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(problem);
        }
        Ok(ToolOutput { text, is_error: problem.is_some() })
    }
}

fn describe(status: ExitStatus) -> Option<String> {
    match (status.code(), status.signal()) {
        (Some(0), _) => None,
        (Some(code), _) => Some(format!("Exit code: {code}")),
        (None, Some(signal)) => Some(format!("Ended by signal {signal}.")),
        (None, None) => Some("Ended for an unknown reason.".to_owned()),
    }
}

fn start(command: &str, directory: &Path) -> io::Result<(Running, pipe::Receiver)> {
    // One pipe for both streams keeps their lines in order.
    let (reader, writer) = io::pipe()?;
    let mut shell = Command::new("bash");
    shell
        .args(["-c", command])
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer)
        // Nothing may wait for a person or open a pager.
        .env("TERM", "dumb")
        .env("PAGER", "cat")
        .env("GIT_PAGER", "cat")
        .env("GIT_EDITOR", "true")
        .env("GIT_TERMINAL_PROMPT", "0");
    // SAFETY: `setsid` is a plain system call, which is allowed between fork and exec.
    #[allow(unsafe_code)]
    unsafe {
        // A session of its own cuts the command off from the user's terminal
        // and puts everything it starts in one process group.
        shell.pre_exec(|| Ok(rustix::process::setsid().map(drop)?));
    }
    let child = shell.spawn()?;
    let group = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
    // `shell` holds the writing ends; the pipe only closes when they are gone.
    drop(shell);
    Ok((Running { child: Some(child), group }, pipe::Receiver::from_owned_fd(OwnedFd::from(reader))?))
}

/// A command and everything it started. Stops all of it when dropped.
struct Running {
    child: Option<Child>,
    group: Option<Pid>,
}

impl Running {
    fn child(&mut self) -> &mut Child {
        self.child.as_mut().expect("the command is only taken when it is stopped")
    }

    async fn stop(&mut self) {
        if let Some(child) = self.child.take() {
            stop(child, self.group).await;
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            signal(self.group, Signal::TERM);
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(stop(child, self.group));
            }
        }
    }
}

async fn stop(mut child: Child, group: Option<Pid>) {
    if signal(group, Signal::TERM) {
        let _ = timeout(GRACE, async {
            let _ = child.wait().await;
            // The shell is gone; wait for what it left behind.
            while signal_exists(group) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        signal(group, Signal::KILL);
    }
    let _ = child.wait().await;
}

/// Returns whether anything was there to receive the signal.
fn signal(group: Option<Pid>, signal: Signal) -> bool {
    group.is_some_and(|group| kill_process_group(group, signal).is_ok())
}

fn signal_exists(group: Option<Pid>) -> bool {
    group.is_some_and(|group| rustix::process::test_kill_process_group(group).is_ok())
}
