//! Turns what agents do into updates for the client.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use kosmo_agent::{
    AgentEvent, AgentId, AgentState, Brief, ChangeKind, Envelope, FileChange, InputSource, SegmentReason, Task,
    TaskStatus, TurnOutcome,
};
use kosmo_llm::{Message, ToolCall};
use kosmo_swarm::Recipes;
use serde_json::{Value, json};

use super::Features;
use crate::{
    text::{self, Spent},
    ui::{subject, tool_label},
};

/// Outputs are cut after this many bytes; the client only shows them.
const MAX_OUTPUT: usize = 64 * 1024;

pub struct Updates {
    features: Features,
    /// The id of the main agent's session. Other agents have their own after a slash.
    session: String,
    folder: PathBuf,
    recipes: Recipes,
    /// Names that are unique in a session, by the ids that providers use again and again.
    calls: HashMap<(AgentId, String), String>,
    /// The answer that is being written, by agent.
    writing: HashMap<AgentId, Writing>,
    briefs: HashMap<AgentId, Brief>,
    /// Agents that the client knows.
    announced: HashSet<AgentId>,
    spent: Spent,
    compaction: Option<String>,
    /// Notices for clients that can't show them. They wait for the next answer.
    held: Vec<String>,
    /// What to send, with the session it belongs to.
    out: Vec<(String, Value)>,
}

struct Writing {
    id: String,
    /// Whether any of the text was sent.
    text: bool,
}

impl Updates {
    pub fn new(features: Features, session: &str, folder: PathBuf, recipes: Recipes) -> Self {
        Self {
            features,
            session: session.to_owned(),
            folder,
            recipes,
            calls: HashMap::new(),
            writing: HashMap::new(),
            briefs: HashMap::new(),
            announced: HashSet::new(),
            spent: Spent::default(),
            compaction: None,
            held: Vec::new(),
            out: Vec::new(),
        }
    }

    pub fn recipes(&self) -> &Recipes {
        &self.recipes
    }

    pub fn session_of(&self, agent: &AgentId) -> String {
        // What the client doesn't know about happens in the main session.
        if *agent == AgentId::main() || !self.features.subagents {
            self.session.clone()
        } else {
            format!("{}/{agent}", self.session)
        }
    }

    pub fn main(&mut self, update: Value) {
        self.out.push((self.session.clone(), update));
    }

    fn send(&mut self, agent: &AgentId, update: Value) {
        self.out.push((self.session_of(agent), update));
    }

    pub fn take(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.out)
    }

    /// Something the user should know that is not part of the conversation.
    pub fn notice(&mut self, severity: &str, text: &str) {
        if self.features.notices {
            self.main(json!({"sessionUpdate": "notice", "severity": severity, "title": text}));
        } else {
            self.held.push(format!("{text}\n\n"));
        }
    }

    /// The client waits for an answer, so that notices can be a part of it.
    pub fn tell_held(&mut self, id: &str) {
        let held = std::mem::take(&mut self.held).concat();
        if !held.is_empty() {
            self.say(&format!("notice-{id}"), &held);
        }
    }

    /// Something that is told like an answer.
    pub fn say(&mut self, id: &str, text: &str) {
        self.main(chunk("agent_message_chunk", id, text));
    }

    /// What happened before. Without `show` it is only remembered.
    pub fn replay(&mut self, history: &[Envelope], show: bool) {
        for envelope in history {
            if envelope.agent == AgentId::main() && show {
                self.event(envelope, true);
            } else {
                self.remember(envelope);
            }
        }
        // Nothing of that goes on.
        self.writing.clear();
        self.compaction = None;
    }

    fn remember(&mut self, envelope: &Envelope) {
        match &envelope.event {
            AgentEvent::Spawned { brief } => {
                self.briefs.insert(envelope.agent.clone(), brief.clone());
            }
            AgentEvent::UsageChanged { total, cost, .. } => self.spent.set(&envelope.agent, *total, *cost),
            _ => {}
        }
    }

    pub fn add(&mut self, envelope: &Envelope) {
        self.remember(envelope);
        if envelope.agent != AgentId::main() {
            if !self.features.subagents {
                return;
            }
            self.announce(&envelope.agent);
            self.child(envelope);
        }
        self.event(envelope, false);
    }

    /// The client has to know an agent, and those above it, before it hears from it.
    pub fn announce(&mut self, agent: &AgentId) {
        if !self.features.subagents || *agent == AgentId::main() || !self.announced.insert(agent.clone()) {
            return;
        }
        let Some(brief) = self.briefs.get(agent).cloned() else { return };
        self.announce(&brief.parent);
        self.tell_parent(
            agent,
            json!({
                "title": agent,
                "description": format!("{}: {}", brief.role, text::one_line(&brief.task, 200)),
                "capabilities": {"cancel": {}},
            }),
        );
    }

    fn tell_parent(&mut self, agent: &AgentId, mut update: Value) {
        let Some(parent) = self.briefs.get(agent).map(|brief| brief.parent.clone()) else { return };
        update["sessionUpdate"] = json!("subagent_update");
        update["sessionId"] = json!(self.session_of(agent));
        self.send(&parent, update);
    }

    /// What the parent hears about its child.
    fn child(&mut self, envelope: &Envelope) {
        let agent = &envelope.agent;
        let state = match &envelope.event {
            AgentEvent::WorkspaceReady { directory, .. } => {
                return self.tell_parent(agent, json!({"cwd": directory}));
            }
            AgentEvent::ApprovalRequested { .. } | AgentEvent::QuestionAsked { .. } => {
                json!({"state": "requires_action"})
            }
            AgentEvent::ApprovalResolved { .. } | AgentEvent::QuestionAnswered { .. } => json!({"state": "running"}),
            AgentEvent::StateChanged { state, detail } => match state {
                AgentState::Running | AgentState::Checking => json!({"state": "running"}),
                AgentState::Waiting | AgentState::Queued | AgentState::Paused => json!({"state": "idle"}),
                AgentState::Done => json!({"state": "idle", "stopReason": "end_turn"}),
                AgentState::Cancelled => json!({"state": "idle", "stopReason": "cancelled"}),
                AgentState::Failed => {
                    let message = if detail.is_empty() { "The agent failed." } else { detail };
                    json!({"state": "idle", "stopReason": "error", "error": {"code": -32603, "message": message}})
                }
            },
            _ => return,
        };
        self.tell_parent(agent, json!({"state": state}));
    }

    fn event(&mut self, envelope: &Envelope, replay: bool) {
        let (agent, seq) = (&envelope.agent, envelope.seq);
        match &envelope.event {
            AgentEvent::TextDelta { text } => {
                let writing = self.writing(agent, seq);
                writing.text = true;
                let update = chunk("agent_message_chunk", &writing.id, text);
                self.send(agent, update);
            }
            AgentEvent::ReasoningDelta { text } => {
                let update = chunk("agent_thought_chunk", &format!("{}-thought", self.writing(agent, seq).id), text);
                self.send(agent, update);
            }
            AgentEvent::Retrying { delay_ms, reason, .. } => {
                // What was written so far doesn't count, so the next text is another message.
                self.writing.remove(agent);
                if self.features.notices {
                    let text = format!("Trying again in {} s: {reason}", delay_ms.div_ceil(1000));
                    self.notice("info", &text);
                }
            }
            AgentEvent::Appended { message, source } => self.appended(agent, seq, message, source.as_ref(), replay),
            AgentEvent::ToolStarted { call_id, .. } => {
                let update = json!({"status": "in_progress"});
                self.call(agent, call_id, update);
            }
            AgentEvent::ToolProgress { call_id, text } => {
                self.call(agent, call_id, json!({"content": [output(text)]}));
            }
            AgentEvent::ToolFinished { call_id, output: said, is_error, changes, .. } => {
                let mut content: Vec<Value> = changes.iter().flat_map(diffs).collect();
                if content.is_empty() || *is_error {
                    content.push(output(said));
                }
                let status = if *is_error { "failed" } else { "completed" };
                self.call(agent, call_id, json!({"status": status, "content": content}));
            }
            AgentEvent::TasksChanged { tasks } => {
                let entries: Vec<Value> = tasks.iter().filter_map(entry).collect();
                self.send(agent, json!({"sessionUpdate": "plan", "entries": entries}));
            }
            AgentEvent::UsageChanged { context, .. } => {
                let mut update = json!({"sessionUpdate": "usage_update", "used": context.used, "size": context.window});
                let cost = match &envelope.event {
                    AgentEvent::UsageChanged { cost, .. } if *agent != AgentId::main() => *cost,
                    _ => self.spent.total().1,
                };
                if let Some(cost) = cost {
                    update["cost"] = json!({"amount": cost, "currency": "USD"});
                }
                self.send(agent, update);
            }
            AgentEvent::Compacting if self.features.compaction && *agent == AgentId::main() => {
                let id = format!("compaction-{seq}");
                self.main(json!({"sessionUpdate": "compaction_update", "compactionId": id, "status": "in_progress"}));
                self.compaction = Some(id);
            }
            AgentEvent::SegmentStarted { reason: SegmentReason::Compacted, .. }
                if self.features.compaction && *agent == AgentId::main() =>
            {
                let id = self.compaction.take().unwrap_or_else(|| format!("compaction-{seq}"));
                self.main(json!({"sessionUpdate": "compaction_update", "compactionId": id, "status": "completed"}));
            }
            AgentEvent::TurnFinished { outcome } => self.finished(agent, outcome),
            AgentEvent::Warning { text } if !replay => self.notice("warning", text),
            _ => {}
        }
    }

    fn writing(&mut self, agent: &AgentId, seq: u64) -> &mut Writing {
        let new = || Writing { id: format!("message-{seq}"), text: false };
        self.writing.entry(agent.clone()).or_insert_with(new)
    }

    fn appended(&mut self, agent: &AgentId, seq: u64, message: &Message, source: Option<&InputSource>, replay: bool) {
        let id = format!("message-{seq}");
        match (message, source) {
            (Message::User { text }, Some(InputSource::Agent(sender))) if self.features.subagents => {
                self.announce(&sender.clone());
                let update = json!({
                    "sessionUpdate": "session_message",
                    "messageId": id,
                    "senderSessionId": self.session_of(sender),
                    "recipientSessionId": self.session_of(agent),
                    "content": [{"type": "text", "text": text}],
                });
                self.send(agent, update);
            }
            (Message::User { text }, source) if replay && !matches!(source, Some(InputSource::Agent(_))) => {
                let written = match self.recipes.recognize(text) {
                    Some((recipe, words)) => format!("/{} {words}", recipe.name).trim_end().to_owned(),
                    None => text.clone(),
                };
                self.send(agent, chunk("user_message_chunk", &id, &written));
            }
            (Message::Assistant(message), _) => {
                let writing = self.writing.remove(agent);
                // Not everything arrives in pieces.
                if !message.text.is_empty() && !writing.is_some_and(|writing| writing.text) {
                    self.send(agent, chunk("agent_message_chunk", &id, &message.text));
                }
                for (index, call) in message.tool_calls.iter().enumerate() {
                    let id = format!("call-{seq}-{index}");
                    self.calls.insert((agent.clone(), call.id.clone()), id.clone());
                    let update = self.new_call(call, &id);
                    self.send(agent, update);
                }
            }
            _ => {}
        }
    }

    fn new_call(&self, call: &ToolCall, id: &str) -> Value {
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": self.title(&call.name, &call.arguments),
            "name": call.name,
            "kind": kind(&call.name),
            "status": "pending",
            "rawInput": call.arguments,
            "locations": self.locations(&call.name, &call.arguments),
        })
    }

    pub fn title(&self, name: &str, arguments: &Value) -> String {
        let subject = subject(name, arguments, &self.folder);
        format!("{} {}", tool_label(name).1, text::one_line(&subject, 200)).trim_end().to_owned()
    }

    fn locations(&self, name: &str, arguments: &Value) -> Vec<Value> {
        if !matches!(name, "file_read" | "file_write" | "file_edit") {
            return Vec::new();
        }
        let place = |path: &str| {
            let mut place = json!({"path": self.folder.join(path)});
            if let Some(line) = arguments["offset"].as_u64().filter(|line| *line > 0) {
                place["line"] = json!(line);
            }
            place
        };
        arguments["path"].as_str().map(place).into_iter().collect()
    }

    /// The name of a call for the client.
    pub fn call_id(&self, agent: &AgentId, call: &str) -> String {
        let known = self.calls.get(&(agent.clone(), call.to_owned()));
        // The client doesn't know it when it doesn't know the agent.
        known.cloned().unwrap_or_else(|| format!("{agent}-{call}"))
    }

    fn call(&mut self, agent: &AgentId, call: &str, mut update: Value) {
        update["sessionUpdate"] = json!("tool_call_update");
        update["toolCallId"] = json!(self.call_id(agent, call));
        self.send(agent, update);
    }

    fn finished(&mut self, agent: &AgentId, outcome: &TurnOutcome) {
        self.writing.remove(agent);
        if *agent == AgentId::main()
            && let Some(id) = self.compaction.take()
        {
            let status = if *outcome == TurnOutcome::Interrupted { "cancelled" } else { "failed" };
            self.main(json!({"sessionUpdate": "compaction_update", "compactionId": id, "status": status}));
        }
    }
}

fn chunk(kind: &str, id: &str, text: &str) -> Value {
    json!({"sessionUpdate": kind, "messageId": id, "content": {"type": "text", "text": text}})
}

/// The end of what a tool said, which is what matters most.
fn output(text: &str) -> Value {
    let start = text.ceil_char_boundary(text.len().saturating_sub(MAX_OUTPUT));
    json!({"type": "content", "content": {"type": "text", "text": &text[start..]}})
}

fn kind(tool: &str) -> &'static str {
    match tool {
        "file_read" | "shell_output" => "read",
        "file_write" | "file_edit" | "apply_patch" => "edit",
        "bash" | "shell_stop" => "execute",
        "grep" | "glob" | "memory_search" | "history" | "mcp_find" => "search",
        "web_fetch" | "web_search" => "fetch",
        "tasks" | "goal_update" => "think",
        _ => "other",
    }
}

fn entry(task: &Task) -> Option<Value> {
    let status = match task.status {
        TaskStatus::Pending => "pending",
        TaskStatus::InProgress => "in_progress",
        TaskStatus::Completed => "completed",
        // There is no word for it, and nobody will do it.
        TaskStatus::Cancelled => return None,
    };
    Some(json!({"content": task.title, "priority": "medium", "status": status}))
}

/// The parts of a file that changed, before and after.
fn diffs(change: &FileChange) -> Vec<Value> {
    let path = match &change.kind {
        ChangeKind::MovedTo(path) => path,
        _ => &change.path,
    };
    let mut parts: Vec<(String, String)> = Vec::new();
    for line in change.diff.lines() {
        if line.starts_with("@@ ") {
            parts.push(Default::default());
            continue;
        }
        let Some((old, new)) = parts.last_mut() else { continue };
        let rest = line.get(1..).unwrap_or_default();
        let sign = line.as_bytes().first();
        if sign == Some(&b'\\') {
            continue;
        }
        if sign != Some(&b'+') {
            *old += &format!("{rest}\n");
        }
        if sign != Some(&b'-') {
            *new += &format!("{rest}\n");
        }
    }
    let diff = |(old, new): (String, String)| {
        let mut diff = json!({"type": "diff", "path": path, "newText": new});
        if change.kind != ChangeKind::Created {
            diff["oldText"] = json!(old);
        }
        diff
    };
    parts.into_iter().map(diff).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_become_diffs() {
        let change = FileChange {
            path: "/p/a.txt".into(),
            kind: ChangeKind::Changed,
            diff:
                "--- a\n+++ b\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n@@ -9 +9 @@\n-nine\n\\ No newline at end of file\n+9\n"
                    .to_owned(),
            added: 2,
            removed: 2,
        };
        let found = diffs(&change);
        assert_eq!(
            found[0],
            json!({"type": "diff", "path": "/p/a.txt", "oldText": "one\ntwo\n", "newText": "one\n2\n"})
        );
        assert_eq!((&found[1]["oldText"], &found[1]["newText"]), (&json!("nine\n"), &json!("9\n")));
        assert!(diffs(&FileChange { kind: ChangeKind::Created, ..change })[0].get("oldText").is_none());
    }
}
