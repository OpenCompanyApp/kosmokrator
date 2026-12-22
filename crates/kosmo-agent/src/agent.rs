use std::{
    collections::{HashMap, VecDeque},
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use futures_util::{FutureExt, future::join_all};
use kosmo_llm::{
    AssistantMessage, Completion, Delta, Effort, LlmClient, LlmError, LlmRequest, Message, Model, RetryPolicy,
    StopReason, ToolCall, ToolResult, Usage,
};
use tokio::sync::{Mutex as AsyncMutex, Notify, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
    Action, AgentCommand, AgentEvent, AgentId, ApprovalRequest, ContextUse, Decision, EventBus, Gate, InputSource,
    ToolContext, ToolError, ToolOutput, ToolSet, TurnOutcome, Verdict,
};

const INTERRUPTED: &str = "Interrupted by the user before it finished.";

/// Everything an agent needs to start.
pub struct AgentConfig {
    pub id: AgentId,
    /// Fixed for the whole conversation, like the tools.
    pub system: String,
    pub model: ModelChoice,
    pub tools: ToolSet,
    pub gate: Arc<dyn Gate>,
    pub approvals: Approvals,
    pub directory: PathBuf,
    /// The conversation so far, for a restored session.
    pub messages: Vec<Message>,
    pub usage: Usage,
}

#[derive(Clone)]
pub struct ModelChoice {
    pub client: Arc<dyn LlmClient>,
    pub model: Arc<Model>,
    pub effort: Effort,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub retry: RetryPolicy,
}

/// What happens when something needs the user's approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approvals {
    Ask,
    /// Nobody is there to answer, so it is refused.
    Refuse,
}

/// Controls a running agent. Cheap to clone.
#[derive(Clone)]
pub struct AgentHandle {
    id: AgentId,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Notify,
}

#[derive(Default)]
struct State {
    inbox: VecDeque<(String, InputSource)>,
    approvals: HashMap<String, oneshot::Sender<Decision>>,
    /// Cancels the running turn.
    turn: Option<CancellationToken>,
    effort: Option<Effort>,
    closing: bool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl AgentHandle {
    pub fn id(&self) -> &AgentId {
        &self.id
    }

    pub fn send(&self, command: AgentCommand) {
        let mut state = self.shared.state();
        match command {
            AgentCommand::Submit { text, source } => state.inbox.push_back((text, source)),
            AgentCommand::Interrupt => {
                if let Some(turn) = &state.turn {
                    turn.cancel();
                }
            }
            AgentCommand::ResolveApproval { id, decision } => {
                if let Some(waiting) = state.approvals.remove(&id) {
                    // The turn may have been interrupted in the meantime.
                    let _ = waiting.send(decision);
                }
            }
            AgentCommand::SetEffort(effort) => state.effort = Some(effort),
            AgentCommand::Close => state.closing = true,
        }
        drop(state);
        self.shared.wake.notify_one();
    }

    pub fn submit(&self, text: impl Into<String>, source: InputSource) {
        self.send(AgentCommand::Submit { text: text.into(), source });
    }

    pub fn is_busy(&self) -> bool {
        let state = self.shared.state();
        state.turn.is_some() || !state.inbox.is_empty()
    }
}

/// One agent: a conversation, a model and tools.
pub struct Agent {
    id: AgentId,
    system: String,
    model: ModelChoice,
    tools: ToolSet,
    gate: Arc<dyn Gate>,
    approvals: Approvals,
    directory: PathBuf,
    messages: Vec<Message>,
    usage: Usage,
    context: ContextUse,
    bus: EventBus,
    shared: Arc<Shared>,
    /// Lets one question reach the user at a time.
    asking: AsyncMutex<()>,
}

enum TurnError {
    Interrupted,
    Failed(String),
}

impl Agent {
    /// Starts the agent on the current tokio runtime.
    pub fn spawn(config: AgentConfig, bus: EventBus) -> AgentHandle {
        let shared = Arc::new(Shared::default());
        let handle = AgentHandle { id: config.id.clone(), shared: shared.clone() };
        let agent = Self {
            id: config.id,
            system: config.system,
            context: ContextUse { used: 0, window: config.model.model.context },
            model: config.model,
            tools: config.tools,
            gate: config.gate,
            approvals: config.approvals,
            directory: config.directory,
            messages: config.messages,
            usage: config.usage,
            bus,
            shared,
            asking: AsyncMutex::new(()),
        };
        tokio::spawn(agent.run());
        handle
    }

    async fn run(mut self) {
        while let Some(cancel) = self.next_turn().await {
            self.emit(AgentEvent::TurnStarted);
            let outcome = match AssertUnwindSafe(self.turn(&cancel)).catch_unwind().await {
                Ok(Ok(())) => TurnOutcome::Completed,
                Ok(Err(TurnError::Interrupted)) => TurnOutcome::Interrupted,
                Ok(Err(TurnError::Failed(error))) => TurnOutcome::Failed { error },
                Err(_) => TurnOutcome::Failed { error: "KosmoKrator hit an internal error.".to_owned() },
            };
            self.close_open_calls();
            self.shared.state().turn = None;
            self.emit(AgentEvent::TurnFinished { outcome });
        }
        self.emit(AgentEvent::Closed);
    }

    /// Waits for input. Returns `None` when the agent should end.
    async fn next_turn(&self) -> Option<CancellationToken> {
        loop {
            {
                let mut state = self.shared.state();
                if !state.inbox.is_empty() {
                    let cancel = CancellationToken::new();
                    state.turn = Some(cancel.clone());
                    return Some(cancel);
                }
                if state.closing {
                    return None;
                }
            }
            self.shared.wake.notified().await;
        }
    }

    async fn turn(&mut self, cancel: &CancellationToken) -> Result<(), TurnError> {
        loop {
            self.take_input();
            let completion = self.ask_model(cancel).await?;
            let Completion { message, stop, .. } = completion;
            let calls = message.tool_calls.clone();

            if let StopReason::Refused { reason } = stop {
                // A refused answer can stop anywhere, so nothing of it is kept.
                let detail = reason.map(|reason| format!(" ({reason})")).unwrap_or_default();
                return Err(TurnError::Failed(format!("The model declined to answer{detail}.")));
            }
            self.append(Message::Assistant(message), None);

            if stop == StopReason::MaxTokens {
                self.continue_after_limit(&calls);
                continue;
            }
            if !calls.is_empty() {
                self.run_tools(calls, cancel).await?;
                continue;
            }
            // A message that arrived during the last answer extends the turn.
            if self.shared.state().inbox.is_empty() {
                return Ok(());
            }
        }
    }

    fn take_input(&mut self) {
        let (inbox, effort) = {
            let mut state = self.shared.state();
            (std::mem::take(&mut state.inbox), state.effort.take())
        };
        if let Some(effort) = effort {
            self.model.effort = effort;
        }
        for (text, source) in inbox {
            self.append(Message::User { text }, Some(source));
        }
    }

    async fn ask_model(&mut self, cancel: &CancellationToken) -> Result<Completion, TurnError> {
        let mut partial = String::new();
        let result = {
            let request = LlmRequest {
                model: &self.model.model,
                system: &self.system,
                messages: &self.messages,
                tools: self.tools.specs(),
                effort: self.model.effort,
                max_tokens: self.model.max_tokens,
                temperature: self.model.temperature,
            };
            let mut on_delta = |delta| {
                self.emit(match delta {
                    Delta::Text(text) => {
                        partial.push_str(&text);
                        AgentEvent::TextDelta { text }
                    }
                    Delta::Reasoning(text) => AgentEvent::ReasoningDelta { text },
                    Delta::ToolCall { name } => AgentEvent::ToolCallDelta { name },
                    Delta::Retry { attempt, delay, reason } => {
                        partial.clear();
                        AgentEvent::Retrying { attempt, delay_ms: delay.as_millis() as u64, reason }
                    }
                });
            };
            tokio::select! {
                result = self.model.retry.complete(&*self.model.client, &request, &mut on_delta) => Some(result),
                () = cancel.cancelled() => None,
            }
        };
        match result {
            Some(Ok(completion)) => {
                self.count(&completion);
                Ok(completion)
            }
            Some(Err(error)) => Err(TurnError::Failed(describe(&error))),
            None => {
                if !partial.trim().is_empty() {
                    self.append(Message::Assistant(AssistantMessage { text: partial, ..Default::default() }), None);
                }
                self.append(Message::notice("The user interrupted your response."), None);
                Err(TurnError::Interrupted)
            }
        }
    }

    fn count(&mut self, completion: &Completion) {
        self.usage += completion.usage;
        self.context.used = completion.usage.input + completion.usage.output;
        self.emit(AgentEvent::UsageChanged {
            total: self.usage,
            cost: self.model.model.price.map(|price| self.usage.cost(&price)),
            context: self.context,
        });
    }

    fn continue_after_limit(&mut self, calls: &[ToolCall]) {
        if calls.is_empty() {
            self.append(
                Message::notice(
                    "Your answer reached the output limit. Continue where you left off, without repeating.",
                ),
                None,
            );
            return;
        }
        // The last call is probably incomplete, and running only some of them
        // would surprise the model.
        let output = "Not executed: your answer reached the output limit. Send smaller tool calls.";
        let results = calls.iter().map(|call| result(call, output, true)).collect();
        self.append(Message::ToolResults { results }, None);
    }

    /// Runs the calls of one answer. Calls that can't disturb each other run at
    /// the same time; the others wait for the ones before them.
    async fn run_tools(&mut self, calls: Vec<ToolCall>, cancel: &CancellationToken) -> Result<(), TurnError> {
        let calls: Vec<PlannedCall> = calls.into_iter().map(|call| self.plan(call)).collect();
        let mut results = Vec::with_capacity(calls.len());
        let mut remaining = calls.as_slice();
        while !remaining.is_empty() {
            let (group, rest) = remaining.split_at(independent(remaining));
            results.extend(join_all(group.iter().map(|call| self.run_tool(call, cancel))).await);
            remaining = rest;
        }
        self.append(Message::ToolResults { results }, None);
        if cancel.is_cancelled() { Err(TurnError::Interrupted) } else { Ok(()) }
    }

    fn plan(&self, call: ToolCall) -> PlannedCall {
        let context = self.tool_context(&call);
        let actions = if let Some(raw) = call.invalid_arguments() {
            Err(ToolError(format!("The arguments are not a valid JSON object: {raw}")))
        } else {
            match self.tools.get(&call.name) {
                Some(tool) => tool.actions(&call.arguments, &context),
                None => Err(ToolError(format!("There is no tool called {:?}.", call.name))),
            }
        };
        PlannedCall { call, context, actions }
    }

    fn tool_context(&self, call: &ToolCall) -> ToolContext {
        let (bus, agent, call_id) = (self.bus.clone(), self.id.clone(), call.id.clone());
        let mut context = ToolContext::new(self.id.clone(), self.directory.clone());
        context.on_progress(move |text| {
            bus.emit(&agent, AgentEvent::ToolProgress { call_id: call_id.clone(), text });
        });
        context
    }

    async fn run_tool(&self, planned: &PlannedCall, cancel: &CancellationToken) -> ToolResult {
        let call = &planned.call;
        self.emit(AgentEvent::ToolStarted {
            call_id: call.id.clone(),
            name: call.name.clone(),
            arguments: call.arguments.clone(),
        });
        let started = Instant::now();
        let outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(ToolError(INTERRUPTED.to_owned())),
            // A tool with a bug should not take the agent down.
            outcome = AssertUnwindSafe(self.permit_and_run(planned)).catch_unwind() => {
                outcome.unwrap_or_else(|_| Err(ToolError(format!("The {} tool crashed.", call.name))))
            }
        };
        let output = outcome.unwrap_or_else(|ToolError(text)| ToolOutput { text, is_error: true });
        self.emit(AgentEvent::ToolFinished {
            call_id: call.id.clone(),
            name: call.name.clone(),
            output: output.text.clone(),
            is_error: output.is_error,
            duration_ms: started.elapsed().as_millis() as u64,
        });
        result(call, &output.text, output.is_error)
    }

    async fn permit_and_run(&self, planned: &PlannedCall) -> Result<ToolOutput, ToolError> {
        let actions = planned.actions.clone()?;
        match self.gate.check(&planned.call.name, &actions).await {
            Verdict::Allow => {}
            Verdict::Deny { reason } => return Err(ToolError(format!("Not allowed: {reason}"))),
            Verdict::Ask { reason } => self.ask_user(&planned.call, actions, reason).await?,
        }
        let tool = self.tools.get(&planned.call.name).ok_or("The tool is gone.")?;
        tool.run(planned.call.arguments.clone(), &planned.context).await
    }

    async fn ask_user(&self, call: &ToolCall, actions: Vec<Action>, reason: String) -> Result<(), ToolError> {
        if self.approvals == Approvals::Refuse {
            return Err(ToolError(format!("Not allowed: {reason} Nobody is available to approve this.")));
        }
        let _turn = self.asking.lock().await;
        // An answer to the previous question may cover this one too.
        if self.gate.check(&call.name, &actions).await == Verdict::Allow {
            return Ok(());
        }

        let id = call.id.clone();
        let request = ApprovalRequest { call_id: id.clone(), tool: call.name.clone(), actions, reason };
        let (sender, answer) = oneshot::channel();
        self.shared.state().approvals.insert(id.clone(), sender);
        let _forget = Forget { shared: &self.shared, id: &id };
        self.emit(AgentEvent::ApprovalRequested { id: id.clone(), request: request.clone() });

        let decision = answer.await.unwrap_or(Decision::Deny { feedback: None });
        self.emit(AgentEvent::ApprovalResolved { id: id.clone(), decision: decision.clone() });
        match decision {
            Decision::Allow => Ok(()),
            Decision::AllowForSession => {
                self.gate.remember(&request);
                Ok(())
            }
            Decision::Deny { feedback: Some(feedback) } => {
                Err(ToolError(format!("The user refused this and said: {feedback}")))
            }
            Decision::Deny { feedback: None } => Err("The user refused this. Don't try to get around it.".into()),
        }
    }

    /// Every tool call needs a result before the conversation can go on. This
    /// only finds something to do after an internal error.
    fn close_open_calls(&mut self) {
        if let Some(Message::Assistant(message)) = self.messages.last()
            && !message.tool_calls.is_empty()
        {
            let results = message.tool_calls.iter().map(|call| result(call, "The call failed.", true)).collect();
            self.append(Message::ToolResults { results }, None);
        }
    }

    fn append(&mut self, message: Message, source: Option<InputSource>) {
        self.messages.push(message.clone());
        self.emit(AgentEvent::Appended { message, source });
    }

    fn emit(&self, event: AgentEvent) {
        self.bus.emit(&self.id, event);
    }
}

struct PlannedCall {
    call: ToolCall,
    context: ToolContext,
    actions: Result<Vec<Action>, ToolError>,
}

/// Withdraws a question when the turn ends before it is answered.
struct Forget<'a> {
    shared: &'a Shared,
    id: &'a str,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.shared.state().approvals.remove(self.id);
    }
}

/// How many calls from the start can run together.
fn independent(calls: &[PlannedCall]) -> usize {
    let actions = |call: &PlannedCall| call.actions.clone().unwrap_or_default();
    let mut running = actions(&calls[0]);
    for (index, call) in calls.iter().enumerate().skip(1) {
        let next = actions(call);
        if next.iter().any(|a| running.iter().any(|b| a.conflicts_with(b))) {
            return index;
        }
        running.extend(next);
    }
    calls.len()
}

fn result(call: &ToolCall, output: &str, is_error: bool) -> ToolResult {
    ToolResult { call_id: call.id.clone(), name: call.name.clone(), output: output.to_owned(), is_error }
}

fn describe(error: &LlmError) -> String {
    let text = error.to_string();
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or(text)
}
