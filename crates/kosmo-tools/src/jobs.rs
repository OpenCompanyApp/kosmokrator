//! Commands that keep running while the agent goes on.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use kosmo_agent::{Action, Tool, ToolContext, ToolError, ToolOutput, parse_arguments};
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::AsyncWriteExt,
    process::ChildStdin,
    sync::{Mutex as AsyncMutex, watch},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use crate::{
    capture::{Capture, latest, take},
    process::{Running, describe},
};

const MAX_RUNNING: usize = 16;
const MAX_WAIT: u64 = 600;
/// Long enough to see a command fail at once.
const FIRST_LOOK: Duration = Duration::from_millis(500);

/// The background commands of one agent. They are stopped with the last clone.
#[derive(Clone)]
pub struct Jobs(Arc<Shared>);

struct Shared {
    outputs: PathBuf,
    jobs: Mutex<BTreeMap<u32, Arc<Job>>>,
}

struct Job {
    command: String,
    capture: Mutex<Capture>,
    /// How it ended, once it has.
    ended: watch::Sender<Option<String>>,
    input: AsyncMutex<Option<ChildStdin>>,
    stop: CancellationToken,
}

impl Drop for Shared {
    fn drop(&mut self) {
        for job in self.jobs.get_mut().unwrap_or_else(PoisonError::into_inner).values() {
            job.stop.cancel();
        }
    }
}

impl Jobs {
    /// Output that is too long for the model is kept in the `outputs` folder.
    pub fn new(outputs: impl Into<PathBuf>) -> Self {
        Self(Arc::new(Shared { outputs: outputs.into(), jobs: Mutex::default() }))
    }

    pub(crate) fn outputs(&self) -> &Path {
        &self.0.outputs
    }

    pub(crate) async fn adopt(
        &self,
        command: String,
        mut running: Running,
        context: &ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let job = Arc::new(Job {
            command,
            capture: Mutex::new(Capture::new(self.outputs())),
            ended: watch::Sender::new(None),
            input: AsyncMutex::new(running.take_input()),
            stop: CancellationToken::new(),
        });
        let id = {
            let mut jobs = self.0.jobs.lock().unwrap_or_else(PoisonError::into_inner);
            if jobs.values().filter(|job| job.ended.borrow().is_none()).count() >= MAX_RUNNING {
                return Err(ToolError(format!(
                    "{MAX_RUNNING} background commands are running already. Stop one with shell_stop first."
                )));
            }
            let id = jobs.last_key_value().map_or(1, |(id, _)| id + 1);
            jobs.insert(id, job.clone());
            id
        };

        let host = context.host();
        let watched = job.clone();
        tokio::spawn(async move {
            let status = running.finish(&watched.capture, watched.stop.cancelled(), || {}).await;
            let how = match status {
                Ok(Some(status)) => describe(status).unwrap_or_else(|| "Finished without errors.".to_owned()),
                Ok(None) => "Stopped.".to_owned(),
                Err(error) => format!("Lost: {error}."),
            };
            let nobody_knows = !watched.stop.is_cancelled();
            // Whoever is waiting for it reports the end.
            let awaited = watched.ended.receiver_count() > 0;
            watched.ended.send_replace(Some(how.clone()));
            if nobody_knows && !awaited {
                let output = latest(&watched.capture, 15);
                let output = if output.is_empty() { output } else { format!("\n\n{output}") };
                host.notify(format!("Background command {id} (`{}`) has ended. {how}{output}", watched.command));
            }
        });

        if let Some(how) = job.wait(FIRST_LOOK).await {
            let output = take(&job.capture, self.outputs());
            let text = format!("{output}\n\nThe command has ended already. {how}").trim_start().to_owned();
            return Ok(ToolOutput { text, is_error: how != "Finished without errors.", ..Default::default() });
        }
        let output = latest(&job.capture, 20);
        Ok(format!("Running in the background with id {id}.\n\n{output}").trim_end().into())
    }

    fn get(&self, id: u32) -> Result<Arc<Job>, ToolError> {
        let jobs = self.0.jobs.lock().unwrap_or_else(PoisonError::into_inner);
        jobs.get(&id).cloned().ok_or_else(|| {
            let known: Vec<String> = jobs.keys().map(u32::to_string).collect();
            let known = if known.is_empty() { "none".to_owned() } else { known.join(", ") };
            ToolError(format!("There is no background command {id}. Known ids: {known}."))
        })
    }
}

impl Job {
    /// Waits for the end. `None` when it is still running after `longest`.
    async fn wait(&self, longest: Duration) -> Option<String> {
        let mut ended = self.ended.subscribe();
        let how = timeout(longest, ended.wait_for(Option::is_some)).await;
        how.ok()?.ok()?.clone()
    }
}

/// Shows what a background command wrote, and can answer it.
pub struct ShellOutput {
    jobs: Jobs,
}

impl ShellOutput {
    pub fn new(jobs: Jobs) -> Self {
        Self { jobs }
    }
}

#[derive(Deserialize)]
struct OutputArguments {
    id: u32,
    input: Option<String>,
    #[serde(default)]
    wait: u64,
}

#[async_trait]
impl Tool for ShellOutput {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "shell_output".to_owned(),
            description:
                "Returns what a background command has written since you last looked, and whether it is still \
                          running. You get a notice when a command ends, so don't keep checking."
                    .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "integer", "description": "The id of the command"},
                    "input": {"type": "string", "description": "Text to send to the command first; end a line with \\n"},
                    "wait": {
                        "type": "integer", "minimum": 0, "maximum": MAX_WAIT,
                        "description": "Seconds to wait for the command to end before returning",
                    },
                },
                "required": ["id"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let OutputArguments { id, .. } = parse_arguments(arguments)?;
        self.jobs.get(id).map(|_| Vec::new())
    }

    async fn run(&self, arguments: Value, _: &ToolContext) -> Result<ToolOutput, ToolError> {
        let OutputArguments { id, input, wait } = parse_arguments(&arguments)?;
        let job = self.jobs.get(id)?;
        if let Some(input) = &input {
            let mut open = job.input.lock().await;
            let Some(pipe) = open.as_mut() else { return Err("The command takes no more input.".into()) };
            let sent = async {
                pipe.write_all(input.as_bytes()).await?;
                pipe.flush().await
            };
            if !matches!(timeout(Duration::from_secs(5), sent).await, Ok(Ok(()))) {
                *open = None;
                return Err("The command did not take the input.".into());
            }
        }
        // An answer to the input needs a moment.
        let wait = if input.is_some() && wait == 0 { FIRST_LOOK } else { Duration::from_secs(wait.min(MAX_WAIT)) };
        let how = job.wait(wait).await;
        let output = take(&job.capture, self.jobs.outputs());
        let output = if output.is_empty() { "(No new output.)" } else { &output };
        let state = how.as_deref().unwrap_or("Still running.");
        Ok(format!("{output}\n\n{state}").into())
    }
}

/// Stops a background command.
pub struct ShellStop {
    jobs: Jobs,
}

impl ShellStop {
    pub fn new(jobs: Jobs) -> Self {
        Self { jobs }
    }
}

#[derive(Deserialize)]
struct StopArguments {
    id: u32,
}

#[async_trait]
impl Tool for ShellStop {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "shell_stop".to_owned(),
            description: "Stops a background command and everything it started.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {"id": {"type": "integer", "description": "The id of the command"}},
                "required": ["id"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let StopArguments { id } = parse_arguments(arguments)?;
        self.jobs.get(id).map(|_| Vec::new())
    }

    async fn run(&self, arguments: Value, _: &ToolContext) -> Result<ToolOutput, ToolError> {
        let StopArguments { id } = parse_arguments(&arguments)?;
        let job = self.jobs.get(id)?;
        job.stop.cancel();
        let how = job.wait(Duration::from_secs(10)).await.unwrap_or_else(|| "It does not react.".to_owned());
        let output = latest(&job.capture, 20);
        Ok(format!("{output}\n\n{how}").trim_start().into())
    }
}
