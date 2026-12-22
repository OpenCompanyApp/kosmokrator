use std::{sync::Mutex, time::Duration};

use async_trait::async_trait;
use kosmo_agent::{Action, Reach, Tool, ToolContext, ToolError, ToolOutput, parse_arguments};
use kosmo_guard::Guard;
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::sleep;

use crate::{
    capture::{Capture, latest, take},
    jobs::Jobs,
    process::{Running, describe},
};

const DEFAULT_SECONDS: u64 = 120;
const MAX_SECONDS: u64 = 7200;

/// Runs shell commands.
pub struct Bash {
    guard: Guard,
    jobs: Jobs,
}

impl Bash {
    pub fn new(guard: Guard, jobs: Jobs) -> Self {
        Self { guard, jobs }
    }
}

#[derive(Deserialize)]
struct Arguments {
    command: String,
    timeout: Option<u64>,
    #[serde(default)]
    background: bool,
    #[serde(default)]
    access: Reach,
    reason: Option<String>,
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
                 longer timeout, and anything it leaves running is stopped when it ends.\n\nFor servers, watchers and \
                 other work you don't want to wait for, set background: you get an id for shell_output and \
                 shell_stop, and a notice when the command ends. Don't use `&`.\n\nCommands run in a sandbox: they \
                 can read most files, but change only the project and temporary files, and have no network. When a \
                 command needs more, set access and say why; the user may be asked."
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The command to run"},
                    "timeout": {
                        "type": "integer", "minimum": 1, "maximum": MAX_SECONDS,
                        "description": "Seconds before the command is stopped; not for background commands",
                    },
                    "background": {"type": "boolean", "description": "Return at once and keep the command running"},
                    "access": {
                        "type": "string", "enum": ["project", "network", "full"],
                        "description": "project (default): the sandbox. network: the sandbox with network and package \
                                        caches, for installing dependencies or fetching. full: no sandbox, only for \
                                        what is impossible inside it",
                    },
                    "reason": {
                        "type": "string",
                        "description": "Why the command needs network or full access, in one short sentence for the user",
                    },
                },
                "required": ["command"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let Arguments { command, access: reach, reason, .. } = parse_arguments(arguments)?;
        if command.trim().is_empty() {
            return Err("The command is empty.".into());
        }
        let reason = reason.filter(|reason| !reason.trim().is_empty());
        if reach != Reach::Project && reason.is_none() {
            return Err("Say in `reason` why the command needs this access.".into());
        }
        Ok(vec![Action::Command { command, reach, reason }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let Arguments { command, timeout, background, access, .. } = parse_arguments(&arguments)?;
        let running = Running::start(&self.guard, access, &command, &context.directory, background)
            .map_err(|error| ToolError(format!("The command could not be started: {error}.")))?;
        if background {
            return self.jobs.adopt(command, running, context).await;
        }

        let seconds = timeout.unwrap_or(DEFAULT_SECONDS).clamp(1, MAX_SECONDS);
        let capture = Mutex::new(Capture::new(self.jobs.outputs()));
        let status = running
            .finish(&capture, sleep(Duration::from_secs(seconds)), || context.progress(latest(&capture, 10)))
            .await
            .map_err(|error| ToolError(format!("The command could not be followed: {error}.")))?;

        let mut text = take(&capture, self.jobs.outputs());
        let problem = match status {
            Some(status) => describe(status),
            None => Some(format!(
                "Stopped after {seconds} seconds. Set a longer timeout if it needs more time, or background."
            )),
        };
        if text.is_empty() && problem.is_none() {
            text.push_str("(No output.)");
        }
        if let Some(problem) = &problem {
            let hint = if self.guard.contain(access).is_some() { sandbox_hint(&text, access) } else { None };
            for line in [Some(&**problem), hint].into_iter().flatten() {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(line);
            }
        }
        Ok(ToolOutput { text, is_error: problem.is_some(), ..Default::default() })
    }
}

/// Explains failures that look like the work of the sandbox.
fn sandbox_hint(output: &str, reach: Reach) -> Option<&'static str> {
    let output = output.to_lowercase();
    let has = |signs: &[&str]| signs.iter().any(|sign| output.contains(sign));
    let network = [
        "could not resolve",
        "couldn't resolve",
        "name resolution",
        "network is unreachable",
        "enotfound",
        "eai_again",
        "failed to lookup address",
        "no such host",
        "nodename nor servname",
    ];
    let files = ["read-only file system", "operation not permitted", "permission denied", "erofs", "eacces"];
    if reach == Reach::Project && has(&network) {
        return Some("The sandbox has no network. If the command needs it, run it again with access set to network.");
    }
    if has(&files) {
        return Some(
            "The sandbox only allows changes in the project and in temporary folders. If the command really has to \
             change something else, run it again with access set to full.",
        );
    }
    None
}
