//! One session of the client: passes on what it asks for and what happens.

use std::{collections::HashMap, path::Path, sync::Arc};

use kosmo_agent::{
    AgentCommand, AgentEvent, AgentId, Answer, ApprovalRequest, Decision, Envelope, InputSource, Question, TurnOutcome,
};
use kosmo_llm::Effort;
use serde_json::{Value, json};
use tokio::{sync::mpsc::UnboundedReceiver, task::JoinSet};

use super::{
    Features,
    peer::{Peer, Problem},
    updates::Updates,
};
use crate::{session::Session, text};

/// What the client wants from a session.
pub enum Ask {
    Prompt {
        id: Value,
        text: String,
    },
    /// Stop the turn, or the agent with this name.
    Cancel(Option<String>),
    SetOption {
        id: Value,
        option: String,
        value: String,
    },
    /// The client doesn't wait for this request any more.
    Forget(Value),
    Close,
}

pub struct Runner {
    session: Session,
    peer: Peer,
    features: Features,
    updates: Updates,
    /// Requests that are answered when the turn is over.
    prompts: Vec<Value>,
    outcome: Option<TurnOutcome>,
    /// Why the work ended early.
    failure: Option<String>,
    cancelled: bool,
    titled: bool,
    /// What agents asked the user: the id of the request, by agent and question.
    asked: HashMap<(AgentId, String), u64>,
    answers: JoinSet<Reply>,
}

/// What the user said to a request of an agent.
struct Reply {
    agent: AgentId,
    command: AgentCommand,
}

impl Runner {
    /// With `replay`, the client first gets everything that happened before.
    pub fn new(session: Session, id: &str, peer: Peer, features: Features, replay: bool) -> Self {
        let folder = session.workshop.folders.current.clone();
        let mut updates = Updates::new(features, id, folder, session.recipes.clone());
        updates.replay(&session.history, replay);
        for notice in &session.notices {
            eprintln!("{notice}");
            updates.notice("info", notice);
        }
        let mut runner = Self {
            peer,
            features,
            updates,
            prompts: Vec::new(),
            outcome: None,
            failure: None,
            cancelled: false,
            titled: session.earlier_messages > 0,
            asked: HashMap::new(),
            answers: JoinSet::new(),
            session,
        };
        runner.flush();
        runner
    }

    pub async fn run(mut self, mut asks: UnboundedReceiver<Ask>) {
        self.updates.main(commands(&self.session));
        loop {
            self.finish();
            self.flush();
            tokio::select! {
                ask = asks.recv() => match ask {
                    None | Some(Ask::Close) => break,
                    Some(ask) => self.do_it(ask),
                },
                Some(envelope) = self.session.events.recv() => self.happened(&envelope),
                Some(Ok(reply)) = self.answers.join_next() => {
                    let handle = self.session.swarm.handle(&reply.agent);
                    handle.iter().for_each(|agent| agent.send(reply.command.clone()));
                }
            }
        }
        self.answer_all(|| Ok(json!({"stopReason": "cancelled"})));
        for request in self.asked.values() {
            self.peer.withdraw(*request);
        }
        self.session.close().await;
    }

    fn flush(&mut self) {
        for (session, update) in self.updates.take() {
            self.peer.update(&session, update);
        }
    }

    fn do_it(&mut self, ask: Ask) {
        match ask {
            Ask::Prompt { id, text } => self.prompt(id, &text),
            Ask::Cancel(Some(agent)) => self.session.swarm.stop(&AgentId::new(&agent)),
            Ask::Cancel(None) => self.cancel(),
            Ask::Forget(id) => {
                if self.prompts.contains(&id) {
                    self.cancel();
                }
            }
            Ask::SetOption { id, option, value } => {
                let result = self.set(&option, &value).map(|()| json!({"configOptions": options(&self.session)}));
                self.peer.answer(&id, result);
            }
            Ask::Close => {}
        }
    }

    fn cancel(&mut self) {
        self.cancelled = true;
        self.session.agent.send(AgentCommand::Interrupt);
        if !self.features.subagents {
            self.session.swarm.stop_all();
        }
    }

    fn prompt(&mut self, id: Value, prompt: &str) {
        if self.cancelled {
            // This is something new.
            self.answer_all(|| Ok(json!({"stopReason": "cancelled"})));
        }
        self.updates.tell_held(&id.to_string());
        let command = match self.command(prompt) {
            Ok(command) => command,
            Err(problem) => {
                self.updates.say(&format!("notice-{id}"), &problem);
                self.flush();
                return self.peer.answer(&id, Ok(json!({"stopReason": "end_turn"})));
            }
        };
        if !self.titled {
            self.titled = true;
            self.updates.main(json!({"sessionUpdate": "session_info_update", "title": text::one_line(prompt, 80)}));
        }
        (self.outcome, self.failure, self.cancelled) = (None, None, false);
        self.prompts.push(id);
        self.session.agent.send(command);
    }

    /// What the agent has to do, or why nothing can be done.
    fn command(&self, prompt: &str) -> Result<AgentCommand, String> {
        let submit = |text: String| AgentCommand::Submit { text, source: InputSource::Acp };
        let Some(line) = prompt.trim().strip_prefix('/') else { return Ok(submit(prompt.to_owned())) };
        let (name, words) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let words = words.trim();
        match name {
            "compact" => Ok(AgentCommand::Compact),
            "goal" => Ok(AgentCommand::SetGoal((!words.is_empty()).then(|| words.to_owned()))),
            name => match self.updates.recipes().get(name) {
                Some(recipe) => recipe.prompt(words).map(submit),
                // A path, or something for the agent to make sense of.
                None => Ok(submit(prompt.to_owned())),
            },
        }
    }

    fn happened(&mut self, envelope: &Arc<Envelope>) {
        let agent = &envelope.agent;
        self.updates.add(envelope);
        let is_main = *agent == AgentId::main();
        match &envelope.event {
            AgentEvent::ApprovalRequested { id, request } => self.ask_permission(agent, id, request),
            AgentEvent::QuestionAsked { id, question } => self.ask_question(agent, id, question),
            AgentEvent::ApprovalResolved { id, .. } | AgentEvent::QuestionAnswered { id, .. } => {
                self.asked.remove(&(agent.clone(), id.clone()));
            }
            AgentEvent::TurnStarted if is_main => {
                self.outcome = None;
                // The report of another agent can still wake it.
                if self.cancelled || (self.failure.is_some() && !self.features.subagents) {
                    self.session.agent.send(AgentCommand::Interrupt);
                }
            }
            AgentEvent::TurnFinished { outcome } => {
                self.withdraw(agent);
                if !is_main {
                    return;
                }
                self.outcome = Some(outcome.clone());
                if let TurnOutcome::Failed { error } = outcome
                    && self.failure.is_none()
                {
                    self.failure = Some(error.clone());
                    if !self.features.subagents {
                        self.session.swarm.stop_all();
                    }
                }
            }
            AgentEvent::Warning { text } => eprintln!("{text}"),
            _ => {}
        }
        if !self.prompts.is_empty() {
            self.updates.tell_held(&envelope.seq.to_string());
        }
    }

    /// Answers the prompts once there is nothing left to do.
    fn finish(&mut self) {
        let swarm_works = !self.features.subagents && self.session.swarm.is_active();
        if self.outcome.is_none() || self.session.agent.is_busy() || !self.session.events.is_empty() || swarm_works {
            return;
        }
        let interrupted = self.outcome.take() == Some(TurnOutcome::Interrupted);
        let failure = self.failure.take();
        if std::mem::take(&mut self.cancelled) || (interrupted && failure.is_none()) {
            return self.answer_all(|| Ok(json!({"stopReason": "cancelled"})));
        }
        match failure {
            None => self.answer_all(|| Ok(json!({"stopReason": "end_turn"}))),
            // Nobody waits for it, but it should be known.
            Some(error) if self.prompts.is_empty() => self.updates.notice("error", &error),
            Some(error) => self.answer_all(|| Err(Problem::failed(error.clone()))),
        }
    }

    fn answer_all(&mut self, result: impl Fn() -> Result<Value, Problem>) {
        // First what belongs to the answer.
        self.flush();
        for id in std::mem::take(&mut self.prompts) {
            self.peer.answer(&id, result());
        }
    }

    /// Takes back what an agent asked before its turn ended.
    fn withdraw(&mut self, agent: &AgentId) {
        self.asked.retain(|(asking, _), request| {
            if asking == agent {
                self.peer.withdraw(*request);
            }
            asking != agent
        });
    }

    /// Asks the client, and lets the agent know what `read` makes of the answer.
    fn ask(
        &mut self,
        agent: &AgentId,
        id: &str,
        method: &str,
        params: Value,
        read: impl FnOnce(Option<Value>) -> AgentCommand + Send + 'static,
    ) {
        self.flush();
        let (request, answer) = self.peer.ask(method, params);
        self.asked.insert((agent.clone(), id.to_owned()), request);
        let agent = agent.clone();
        self.answers.spawn(async move { Reply { agent, command: read(answer.await.ok().flatten()) } });
    }

    fn ask_permission(&mut self, agent: &AgentId, id: &str, request: &ApprovalRequest) {
        let actions: Vec<String> = request.actions.iter().map(text::action).collect();
        let who = if *agent == AgentId::main() { String::new() } else { format!("{agent}: ") };
        let title = actions.first().map_or(request.tool.as_str(), String::as_str);
        let always = match request.session.as_str() {
            "" => "Allow for this session".to_owned(),
            what => format!("Allow for this session: {what}"),
        };
        let params = json!({
            "sessionId": self.updates.session_of(agent),
            "toolCall": {
                "toolCallId": self.updates.call_id(agent, &request.call_id),
                "title": format!("{who}{}", text::one_line(title, 200)),
                "content": [{
                    "type": "content",
                    "content": {"type": "text", "text": format!("{}\n\n{}", request.reason, actions.join("\n"))},
                }],
            },
            "options": [
                {"optionId": "once", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "session", "name": always, "kind": "allow_always"},
                {"optionId": "no", "name": "Don't allow", "kind": "reject_once"},
            ],
        });
        let approval = id.to_owned();
        self.ask(agent, id, "session/request_permission", params, move |answer| {
            let outcome = answer.map(|answer| answer["outcome"].clone()).unwrap_or_default();
            let chosen = outcome["optionId"].as_str().filter(|_| outcome["outcome"] == "selected");
            let decision = match chosen {
                Some("once") => Decision::Allow,
                Some("session") => Decision::AllowForSession,
                _ => Decision::Deny { feedback: None },
            };
            AgentCommand::ResolveApproval { id: approval, decision }
        });
    }

    fn ask_question(&mut self, agent: &AgentId, id: &str, question: &Question) {
        let params = json!({
            "sessionId": self.updates.session_of(agent),
            "mode": "form",
            "message": question.text,
            "requestedSchema": form(question),
        });
        let asked = id.to_owned();
        self.ask(agent, id, "elicitation/create", params, move |answer| {
            let accepted = answer.filter(|answer| answer["action"] == "accept");
            AgentCommand::Answer { id: asked, answer: accepted.and_then(|answer| read_form(&answer["content"])) }
        });
    }

    pub fn options(&self) -> Value {
        options(&self.session)
    }

    fn set(&self, option: &str, value: &str) -> Result<(), Problem> {
        let options = self.options();
        let known = options.as_array().into_iter().flatten().find(|known| known["id"] == option);
        let known = known.ok_or_else(|| Problem::params(format!("There is no option {option:?}.")))?;
        if !known["options"].as_array().is_some_and(|values| values.iter().any(|known| known["value"] == value)) {
            return Err(Problem::params(format!("{option} can't be {value:?}.")));
        }
        let workshop = &self.session.workshop;
        match option {
            "model" => {
                let (provider, model) = value.split_once('/').unwrap_or((value, ""));
                let model = workshop.switch(Some(provider), Some(model)).map_err(Problem::failed)?;
                self.session.agent.set_model(model);
            }
            "effort" => {
                let effort: Effort = value.parse().map_err(Problem::params)?;
                workshop.set_effort(effort);
                self.session.agent.send(AgentCommand::SetEffort(effort));
            }
            _ => workshop.guard.set_prometheus(value == "prometheus"),
        }
        Ok(())
    }
}

/// What the user can change while the session is open.
fn options(session: &Session) -> Value {
    let workshop = &session.workshop;
    let choice = workshop.choice();
    let current = choice.id();
    let mut models: Vec<Value> = workshop
        .offers()
        .unwrap_or_default()
        .into_iter()
        .filter(|offer| offer.ready || offer.id == current)
        .map(|offer| json!({"value": offer.id, "name": offer.label, "description": offer.details}))
        .collect();
    if models.iter().all(|model| model["value"] != current) {
        models.insert(0, json!({"value": current, "name": choice.label()}));
    }
    let levels = Effort::ALL.into_iter().filter(|effort| choice.model.supported_effort(*effort) == *effort);
    let levels: Vec<Value> = levels.map(|effort| json!({"value": effort.as_str(), "name": effort.as_str()})).collect();
    let mut options = vec![
        json!({
            "id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": current, "options": models,
        }),
        json!({
            "id": "effort", "name": "Effort", "description": "How hard the model thinks",
            "category": "thought_level", "type": "select",
            "currentValue": choice.model.supported_effort(workshop.effort()).as_str(), "options": levels,
        }),
    ];
    if !workshop.read_only {
        options.push(json!({
            "id": "permissions", "name": "Permissions", "category": "mode", "type": "select",
            "currentValue": if workshop.guard.prometheus() { "prometheus" } else { "ask" },
            "options": [
                {
                    "value": "ask", "name": "Ask",
                    "description": "Works freely in the project's sandbox and asks before it leaves it",
                },
                {
                    "value": "prometheus", "name": "Prometheus",
                    "description": "Never asks. What is forbidden stays so",
                },
            ],
        }));
    }
    json!(options)
}

fn commands(session: &Session) -> Value {
    let own = [
        json!({"name": "compact", "description": "Replace the conversation so far with a summary"}),
        json!({
            "name": "goal", "description": "Work until this is reached; without words, forget the goal",
            "input": {"hint": "what to reach"},
        }),
    ];
    let recipes = session.recipes.iter().map(|recipe| {
        let mut command = json!({"name": recipe.name, "description": recipe.description});
        if let Some(input) = recipe.input.as_ref().or(recipe.default.as_ref()) {
            command["input"] = json!({"hint": input});
        }
        command
    });
    let all: Vec<Value> = own.into_iter().chain(recipes).collect();
    json!({"sessionUpdate": "available_commands_update", "availableCommands": all})
}

fn form(question: &Question) -> Value {
    if question.options.is_empty() {
        let answer = json!({"type": "string", "title": "Answer"});
        return json!({"type": "object", "properties": {"answer": answer}, "required": ["answer"]});
    }
    let choices: Vec<Value> = question
        .options
        .iter()
        .map(|option| {
            let title = match option.description.as_str() {
                "" => option.label.clone(),
                description => format!("{}: {description}", option.label),
            };
            json!({"const": option.label, "title": title})
        })
        .collect();
    let choice = if question.multiple {
        json!({"type": "array", "title": "Answers", "items": {"anyOf": choices}})
    } else {
        json!({"type": "string", "title": "Answer", "oneOf": choices})
    };
    json!({
        "type": "object",
        "properties": {"answer": choice, "other": {"type": "string", "title": "In your own words"}},
    })
}

/// `None` when nothing was filled in.
fn read_form(content: &Value) -> Option<Answer> {
    let mut parts: Vec<&str> = match &content["answer"] {
        Value::Array(answers) => answers.iter().filter_map(Value::as_str).collect(),
        answer => answer.as_str().into_iter().collect(),
    };
    parts.extend(content["other"].as_str());
    parts.retain(|part| !part.trim().is_empty());
    (!parts.is_empty()).then(|| Answer(parts.join(", ")))
}

/// The text of a prompt, with what the client put into it.
pub fn words(prompt: &Value, folder: &Path) -> Result<String, Problem> {
    let blocks = prompt.as_array().ok_or_else(|| Problem::params("The prompt has to be a list of content."))?;
    let mut text = String::new();
    let mut attached = String::new();
    for block in blocks {
        let given = |key: &str| {
            let missing = || Problem::params(format!("Content in the prompt has no {key}."));
            block[key].as_str().ok_or_else(missing)
        };
        match given("type")? {
            "text" => text.push_str(given("text")?),
            "resource_link" => {
                let uri = given("uri")?;
                text.push_str(&match file(uri, folder) {
                    Some(path) => format!("@{path}"),
                    None => format!("{} ({uri})", given("name")?),
                });
            }
            "resource" => {
                let resource = &block["resource"];
                let (Some(uri), Some(content)) = (resource["uri"].as_str(), resource["text"].as_str()) else {
                    return Err(Problem::params("Only text can be part of a prompt."));
                };
                let name = file(uri, folder).unwrap_or_else(|| uri.to_owned());
                let longest = content.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(longest.max(2) + 1);
                attached.push_str(&format!("\n\nContent of {name}:\n\n{fence}\n{}\n{fence}", content.trim_end()));
            }
            kind => return Err(Problem::params(format!("A prompt can't have content of the type {kind:?}."))),
        }
    }
    text.push_str(&attached);
    if text.trim().is_empty() {
        return Err(Problem::params("The prompt is empty."));
    }
    Ok(text)
}

/// The path of a `file://` address, from the folder when it is in there.
fn file(uri: &str, folder: &Path) -> Option<String> {
    let path = uri.strip_prefix("file://")?;
    // A line or a symbol.
    let (path, part) = path.split_once('#').map_or((path, String::new()), |(path, part)| (path, format!(" ({part})")));
    let path = decode(path)?;
    let short = Path::new(&path).strip_prefix(folder).ok().filter(|short| !short.as_os_str().is_empty());
    Some(short.map_or_else(|| path.clone(), |short| short.display().to_string()) + &part)
}

fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((byte, after)) = rest.split_first() {
        rest = after;
        if *byte != b'%' {
            bytes.push(*byte);
            continue;
        }
        let digits = std::str::from_utf8(rest.get(..2)?).ok()?;
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
        rest = &rest[2..];
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use kosmo_agent::QuestionOption;

    use super::*;

    #[test]
    fn prompts_become_text() {
        let prompt = json!([
            {"type": "text", "text": "Look at "},
            {"type": "resource_link", "uri": "file:///p/a%20b.rs#L3", "name": "a b.rs"},
            {"type": "text", "text": " and "},
            {"type": "resource_link", "uri": "https://example.com", "name": "this"},
            {"type": "resource", "resource": {"uri": "file:///q/c.md", "text": "```\ncode\n```\n"}},
        ]);
        let text = words(&prompt, Path::new("/p")).unwrap();
        let expected =
            "Look at @a b.rs (L3) and this (https://example.com)\n\nContent of /q/c.md:\n\n````\n```\ncode\n```\n````";
        assert_eq!(text, expected);
        for bad in [json!([]), json!("a"), json!([{"type": "text", "text": " "}]), json!([{"type": "image"}])] {
            assert!(words(&bad, Path::new("/p")).is_err(), "{bad}");
        }
    }

    #[test]
    fn questions_become_forms() {
        let option =
            |label: &str, description: &str| QuestionOption { label: label.into(), description: description.into() };
        let mut question =
            Question { text: "Which?".into(), options: vec![option("A", "good"), option("B", "")], multiple: true };
        let choices = json!([{"const": "A", "title": "A: good"}, {"const": "B", "title": "B"}]);
        assert_eq!(form(&question)["properties"]["answer"]["items"]["anyOf"], choices);
        question.multiple = false;
        assert_eq!(form(&question)["properties"]["answer"]["oneOf"], choices);

        let read = |content: Value| read_form(&content).map(|answer| answer.0);
        assert_eq!(read(json!({"answer": ["A", "B"], "other": "and C"})).unwrap(), "A, B, and C");
        assert_eq!(read(json!({"answer": "A", "other": ""})).unwrap(), "A");
        assert_eq!(read(json!({})), None);
    }
}
