use std::{fmt::Write as _, sync::Arc};

use async_trait::async_trait;
use futures_util::future::join_all;
use kosmo_agent::{
    Action, AgentId, AgentState, Finish, InputSource, Tool, ToolContext, ToolError, ToolOutput, parse_arguments,
};
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Access, Spec, Swarm, report, swarm::Member};

/// How many agents one call can start.
const MAX_AGENTS: usize = 100;

/// Starts agents.
pub(crate) struct Agents {
    swarm: Swarm,
    read_only: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    agents: Vec<Spec>,
    #[serde(default)]
    background: bool,
}

impl Agents {
    pub fn new(swarm: Swarm, read_only: bool) -> Self {
        Self { swarm, read_only }
    }
}

#[async_trait]
impl Tool for Agents {
    fn spec(&self) -> ToolSpec {
        let options = self.swarm.options();
        let mut description = format!(
            "Starts one or more agents that each do a task on their own, at the same time. Use them for parts of the \
             work that are independent and large enough, to look at many things at once, or for a second look at \
             something. For a small task, doing it yourself is faster.\n\n\
             - An agent knows nothing of this conversation. Its task has to say everything: the goal, the paths, what \
             is known already, the limits, and what to report.\n\
             - You get what each one reports. The user doesn't see it, so tell them what matters.\n\
             - Up to {} agents work at once; more wait for their turn.\n",
            options.concurrency
        );
        if !self.read_only && options.isolate {
            description.push_str(
                "- Agents that change files work in their own copy of the project, as it is now. Their changes are \
                 merged into your folder when they finish. Still, divide the work so that they change different files.\
                 \n",
            );
        }
        description.push_str("\nRoles:");
        for role in options.roles.iter().filter(|role| !self.read_only || role.access != Access::Write) {
            let _ = write!(description, "\n- {}: {}.", role.name, role.description.trim_end_matches('.'));
        }
        let text = |description: &str| json!({"type": "string", "description": description});
        let default = if self.read_only { "explore" } else { "general" };
        let mut properties = json!({
            "id": text("A short name such as `api-tests`, to refer to it"),
            "role": text(&format!("Default: {default}")),
            "task": text("Everything it needs to know"),
            "depends_on": {
                "type": "array", "items": {"type": "string"},
                "description": "Ids of your agents that have to finish first; it gets their reports",
            },
            "group": text("Agents of the same group work one after another"),
            "model": text("Another model than usual; only when the user asks for it"),
            "budget": {"type": "number", "description": "The most it may cost, in US dollars"},
        });
        if !self.read_only {
            properties["verify"] = json!({
                "type": "boolean",
                "description": "Has another agent check the changes before they are merged; for work that is risky",
            });
        }
        ToolSpec {
            name: "agent".to_owned(),
            description,
            parameters: json!({
                "type": "object",
                "properties": {
                    "agents": {
                        "type": "array", "minItems": 1, "maxItems": MAX_AGENTS,
                        "items": {
                            "type": "object",
                            "properties": properties,
                            "required": ["task"],
                            "additionalProperties": false,
                        },
                    },
                    "background": {
                        "type": "boolean",
                        "description": "Go on at once, and get each report as a message when it is there. Without \
                                        this, the call waits for all of them. Don't wait in other ways: when you have \
                                        nothing else to do, end your answer and you are called again",
                    },
                },
                "required": ["agents"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let start: Start = parse_arguments(arguments)?;
        if start.agents.len() > MAX_AGENTS {
            return Err(ToolError(format!("Start at most {MAX_AGENTS} agents in one call.")));
        }
        // Changes made in the same answer come first.
        Ok(vec![Action::Read { path: context.directory.clone() }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let Start { agents, background } = parse_arguments(&arguments)?;
        let started = self.swarm.start(&context.agent, agents, background)?;
        if background {
            let ids: Vec<&str> = started.iter().map(|member| member.id.as_str()).collect();
            return Ok(format!("Started: {}. You get their reports as messages.", ids.join(", ")).into());
        }
        let mut waiting = Waiting { swarm: &self.swarm, children: &started, parent: self.swarm.member(&context.agent) };
        waiting.step_aside();
        let reports = join_all(started.iter().map(|member| member.finished())).await;
        waiting.come_back().await;

        let texts: Vec<String> =
            started.iter().zip(&reports).map(|(member, report)| report::describe(member, report)).collect();
        Ok(ToolOutput {
            text: texts.join("\n\n"),
            is_error: reports.iter().all(|report| report.state != AgentState::Done),
            changes: reports.into_iter().flat_map(|report| report.changes).collect(),
            finish: None,
        })
    }
}

/// While an agent waits for others, one of them can have its place. When the
/// call is given up, the others stop.
struct Waiting<'a> {
    swarm: &'a Swarm,
    children: &'a [Arc<Member>],
    /// `None` for the main agent, which needs no place.
    parent: Option<Arc<Member>>,
}

impl Waiting<'_> {
    fn step_aside(&mut self) {
        let Some(parent) = &self.parent else { return };
        {
            let mut live = parent.live();
            if live.slot.take().is_none() {
                drop(live);
                // Another call of the same answer did already.
                self.parent = None;
                return;
            }
            live.aside = true;
        }
        self.swarm.set_state(parent, AgentState::Waiting, "for its agents");
    }

    async fn come_back(mut self) {
        if let Some(parent) = &self.parent {
            self.swarm.take_slot(parent, true).await;
            parent.live().aside = false;
        }
        self.parent = None;
        self.children = &[];
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Some(parent) = &self.parent {
            parent.live().aside = false;
        }
        for child in self.children {
            if !child.state().is_final() {
                self.swarm.stop_quietly(child);
            }
        }
    }
}

/// Looks after agents that were started.
pub(crate) struct Control {
    swarm: Swarm,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    action: Do,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Do {
    Status,
    Message,
    Stop,
}

impl Control {
    pub fn new(swarm: Swarm) -> Self {
        Self { swarm }
    }

    fn status(&self, parent: &AgentId) -> String {
        let mut text = String::new();
        for info in self.swarm.members() {
            if !self.swarm.works_for(&info.id, parent) {
                continue;
            }
            let _ = write!(text, "- {} ({}): {}", info.id, info.brief.role, info.state.name());
            if !info.detail.is_empty() {
                let _ = write!(text, " {}", info.detail);
            }
            if let Some(cost) = info.cost {
                let _ = write!(text, ", ${cost:.2}");
            }
            if !info.latest.is_empty() && !info.state.is_final() {
                let latest = info.latest.split_whitespace().collect::<Vec<_>>().join(" ");
                let _ = write!(text, ". Last said: {}", &latest[..latest.floor_char_boundary(200)]);
            }
            text.push('\n');
        }
        if text.is_empty() { "You have no agents.".to_owned() } else { text.trim_end().to_owned() }
    }
}

#[async_trait]
impl Tool for Control {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "agent_control".to_owned(),
            description: "Looks after agents you started.\n\n\
                          - `status` lists them and what they are doing. Don't use it to wait: reports come by \
                          themselves.\n\
                          - `message` tells one something. An agent that has finished still knows everything about its \
                          task: with a message it goes on, for example to repair something, and its new report comes \
                          as a message.\n\
                          - `stop` ends its work."
                .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["status", "message", "stop"]},
                    "id": {"type": "string", "description": "The agent, for `message` and `stop`"},
                    "message": {"type": "string"},
                },
                "required": ["action"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let order: Order = parse_arguments(arguments)?;
        if order.action != Do::Status && order.id.is_none() {
            return Err("Say which agent with `id`.".into());
        }
        if order.action == Do::Message && order.message.is_none_or(|message| message.trim().is_empty()) {
            return Err("There is no message.".into());
        }
        Ok(Vec::new())
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let order: Order = parse_arguments(&arguments)?;
        let parent = &context.agent;
        if order.action == Do::Status {
            return Ok(self.status(parent).into());
        }
        let id = AgentId::new(order.id.as_deref().unwrap_or_default());
        let member = self.swarm.member(&id).filter(|_| self.swarm.works_for(&id, parent));
        let member = member.ok_or_else(|| ToolError(format!("You have no agent {id}.\n{}", self.status(parent))))?;
        let ended = member.state().is_final();
        match order.action {
            Do::Stop if ended => Ok(format!("{id} has ended already.").into()),
            Do::Stop => {
                self.swarm.stop_quietly(&member);
                let report = member.finished().await;
                Ok(report::describe(&member, &report).into())
            }
            _ => {
                let source = InputSource::Agent(parent.clone());
                self.swarm.message(&id, order.message.unwrap_or_default(), source)?;
                Ok(if ended { format!("{id} goes on. You get its new report as a message.") } else { "Sent.".into() }
                    .into())
            }
        }
    }
}

/// How an agent of the swarm ends its work.
pub(crate) struct Reporting {
    swarm: Swarm,
}

#[derive(Deserialize)]
struct Outcome {
    success: bool,
    result: String,
}

impl Reporting {
    pub fn new(swarm: Swarm) -> Self {
        Self { swarm }
    }
}

#[async_trait]
impl Tool for Reporting {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "report".to_owned(),
            description: "Ends your work and gives the result to the agent that started you. Call it once, alone, \
                          when everything is done."
                .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "success": {"type": "boolean", "description": "Whether the task is done"},
                    "result": {"type": "string", "description": "What you found or did, or why it didn't work"},
                },
                "required": ["success", "result"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let Outcome { result, .. } = parse_arguments(arguments)?;
        if result.trim().is_empty() {
            return Err("The result is empty. Say what you found or did.".into());
        }
        // Other calls of the same answer come first.
        Ok(vec![Action::Read { path: context.directory.clone() }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let Outcome { success, result } = parse_arguments(&arguments)?;
        let active = self.swarm.active_children(&context.agent);
        if !active.is_empty() {
            let ids: Vec<&str> = active.iter().map(|child| child.id.as_str()).collect();
            return Err(ToolError(format!(
                "Agents of yours are still working: {}. End your answer to wait for their reports, or stop them.",
                ids.join(", ")
            )));
        }
        let member = self.swarm.member(&context.agent).ok_or("You are not part of a swarm.")?;
        member.live().said = Some((success, result.trim().to_owned()));
        Ok(ToolOutput { text: "Reported.".to_owned(), finish: Some(Finish::Turn), ..Default::default() })
    }
}
