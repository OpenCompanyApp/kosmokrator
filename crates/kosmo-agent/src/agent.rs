use std::{panic::AssertUnwindSafe, path::PathBuf, sync::Arc, time::Instant};

use futures_util::{FutureExt, future::join_all};
use kosmo_llm::{
    AssistantMessage, Completion, Delta, Effort, LlmClient, LlmError, LlmRequest, Message, Model, RetryPolicy,
    StopReason, ToolCall, ToolResult, Usage,
};
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
    Action, AgentEvent, AgentHandle, AgentId, ApprovalRequest, Budget, ContextUse, Conversation, Decision, EventBus,
    Finish, Gate, Goal, GoalStatus, InputSource, SegmentReason, SystemPrompt, ToolContext, ToolError, ToolOutput,
    ToolSet, TurnOutcome, Verdict,
    compact::{self, COMPACT_AT},
    conversation::{estimate, missing_results},
    handle::{Forget, Host, Input, Shared},
    repetition::{Advice, Repetition},
};

const GOAL: &str = "The user set a goal. Work towards it on your own until it is reached, and check that it really is. \
Then call goal_update with `reached`. Only when you can't go on without the user, call it with `blocked` and say what \
you need. The goal:";
const GOAL_REMINDER: &str = "The goal is still open. Go on with the next step, or call goal_update when it is reached \
or when you can't go on without the user.";
const INTERRUPTED: &str = "Interrupted by the user before it finished.";

/// Everything an agent needs to start.
pub struct AgentConfig {
    pub id: AgentId,
    pub system: SystemPrompt,
    pub model: ModelChoice,
    pub tools: ToolSet,
    pub gate: Arc<dyn Gate>,
    pub approvals: Approvals,
    pub directory: PathBuf,
    /// What happened so far, for a restored session.
    pub conversation: Option<Conversation>,
    /// How full the context may get before it is summarized, in percent.
    pub compact_at: u8,
    /// How many answers the model may give in one turn; `None` for no limit.
    pub max_answers: Option<u32>,
    /// Money this agent may spend, alone or together with others.
    pub budgets: Vec<Arc<Budget>>,
    /// Ends turns that repeat themselves. For agents nobody watches.
    pub stop_repetition: bool,
    /// Held while the user is asked something. Agents that share it take turns.
    pub asking: Arc<AsyncMutex<()>>,
}

impl AgentConfig {
    /// An agent that starts from nothing.
    pub fn new(id: AgentId, system: SystemPrompt, model: ModelChoice, tools: ToolSet, gate: Arc<dyn Gate>) -> Self {
        Self {
            id,
            system,
            model,
            tools,
            gate,
            approvals: Approvals::Ask,
            directory: PathBuf::from("."),
            conversation: None,
            compact_at: COMPACT_AT,
            max_answers: None,
            budgets: Vec::new(),
            stop_repetition: false,
            asking: Arc::default(),
        }
    }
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

/// One agent: a conversation, a model and tools.
pub struct Agent {
    handle: AgentHandle,
    build_system: SystemPrompt,
    model: ModelChoice,
    tools: ToolSet,
    gate: Arc<dyn Gate>,
    approvals: Approvals,
    directory: PathBuf,
    /// Fixed until the next segment, like the tools and earlier messages.
    system: String,
    messages: Vec<Message>,
    /// Whether the record has the beginning of this conversation.
    recorded: bool,
    usage: Usage,
    /// Of the requests whose price is known.
    cost: Option<f64>,
    context: ContextUse,
    compact_at: u8,
    max_answers: Option<u32>,
    budgets: Vec<Arc<Budget>>,
    /// The model knows that the money is almost spent.
    warned: bool,
    stop_repetition: bool,
    goal: Option<Goal>,
    bus: EventBus,
}

enum TurnError {
    Interrupted,
    Failed(String),
}

enum Work {
    Turn(CancellationToken),
    Compact(CancellationToken),
}

impl Agent {
    /// Starts the agent on the current tokio runtime.
    pub fn spawn(config: AgentConfig, bus: EventBus) -> AgentHandle {
        let handle = AgentHandle { id: config.id, shared: Arc::new(Shared::new(config.asking)) };
        let conversation = config.conversation.unwrap_or_default();
        let mut agent = Self {
            handle: handle.clone(),
            context: ContextUse { used: 0, window: config.model.model.context },
            model: config.model,
            tools: config.tools,
            gate: config.gate,
            approvals: config.approvals,
            directory: config.directory,
            system: (config.system)(),
            build_system: config.system,
            messages: conversation.messages,
            recorded: false,
            usage: conversation.usage,
            cost: conversation.cost,
            compact_at: config.compact_at,
            max_answers: config.max_answers,
            budgets: config.budgets,
            warned: false,
            stop_repetition: config.stop_repetition,
            goal: conversation.goal,
            bus,
        };
        if !agent.messages.is_empty() {
            agent.recorded = agent.system == conversation.system && agent.tools.specs() == conversation.tools;
            agent.context.used = agent.estimate_all();
        }
        tokio::spawn(agent.run());
        handle
    }

    fn shared(&self) -> &Shared {
        &self.handle.shared
    }

    async fn run(mut self) {
        while let Some(work) = self.next_work().await {
            self.emit(AgentEvent::TurnStarted);
            let working = async {
                match work {
                    Work::Turn(cancel) => self.turn(&cancel).await,
                    Work::Compact(cancel) => self.compact(&cancel).await,
                }
            };
            let outcome = match AssertUnwindSafe(working).catch_unwind().await {
                Ok(Ok(())) => TurnOutcome::Completed,
                Ok(Err(TurnError::Interrupted)) => TurnOutcome::Interrupted,
                Ok(Err(TurnError::Failed(error))) => TurnOutcome::Failed { error },
                Err(_) => TurnOutcome::Failed { error: "KosmoKrator hit an internal error.".to_owned() },
            };
            if !matches!(outcome, TurnOutcome::Completed) {
                self.end_goal(GoalStatus::Paused);
            }
            // Only finds something after an internal error.
            if let Some(results) = missing_results(&self.messages, "The call failed.") {
                self.append(results, None);
            }
            self.shared().state().turn = None;
            self.emit(AgentEvent::TurnFinished { outcome });
        }
        self.emit(AgentEvent::Closed);
    }

    /// Waits for something to do. Returns `None` when the agent should end.
    async fn next_work(&self) -> Option<Work> {
        loop {
            {
                let mut state = self.shared().state();
                let compact = std::mem::take(&mut state.compact);
                if compact || state.has_input() || state.goal.is_some() {
                    let cancel = CancellationToken::new();
                    state.turn = Some(cancel.clone());
                    return Some(if compact { Work::Compact(cancel) } else { Work::Turn(cancel) });
                }
                if state.closing {
                    return None;
                }
            }
            self.shared().wake.notified().await;
        }
    }

    async fn turn(&mut self, cancel: &CancellationToken) -> Result<(), TurnError> {
        if !self.recorded {
            let reason = if self.messages.is_empty() { SegmentReason::Started } else { SegmentReason::Resumed };
            let messages = Conversation::without_native(&self.messages);
            self.start_segment(reason, messages);
        }
        let mut repetition = Repetition::default();
        // Answers in a row without a call, while there is a goal.
        let mut idle = 0;
        for answers in 0.. {
            if let Some(max) = self.max_answers.filter(|max| answers >= *max) {
                return Err(TurnError::Failed(format!("Stopped after {max} answers, the limit for this task.")));
            }
            self.wait_while_paused(cancel).await?;
            let before = self.messages.len();
            self.take_input();
            // The user only took back the goal.
            if answers == 0 && self.messages.len() == before {
                return Ok(());
            }
            self.watch_budgets()?;
            if self.context.used * 100 >= self.context.window * u64::from(self.compact_at) {
                self.compact(cancel).await?;
            }
            let Completion { message, stop, .. } = self.ask_model(cancel).await?;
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
                idle = 0;
                let (results, finish) = self.run_tools(&calls, cancel).await?;
                match finish {
                    Some(Finish::Turn) => break,
                    Some(Finish::Goal(status)) => self.end_goal(status),
                    None => {}
                }
                if self.stop_repetition {
                    self.stop_when_stuck(repetition.check(&calls, &results))?;
                }
                continue;
            }
            // A message that arrived during the last answer extends the turn.
            if self.shared().state().has_input() {
                continue;
            }
            if self.goal.as_ref().is_none_or(|goal| goal.status != GoalStatus::Active) {
                break;
            }
            idle += 1;
            if idle == 3 {
                self.end_goal(GoalStatus::Paused);
                break;
            }
            self.append(Message::notice(GOAL_REMINDER), None);
        }
        Ok(())
    }

    fn end_goal(&mut self, status: GoalStatus) {
        if let Some(goal) = &mut self.goal
            && goal.status == GoalStatus::Active
        {
            goal.status = status;
            let goal = self.goal.clone();
            self.emit(AgentEvent::GoalChanged { goal });
        }
    }

    async fn wait_while_paused(&self, cancel: &CancellationToken) -> Result<(), TurnError> {
        while self.shared().state().paused {
            tokio::select! {
                () = self.shared().wake.notified() => {}
                () = cancel.cancelled() => return Err(TurnError::Interrupted),
            }
        }
        Ok(())
    }

    fn watch_budgets(&mut self) -> Result<(), TurnError> {
        if let Some(budget) = self.budgets.iter().find(|budget| budget.is_used_up()) {
            return Err(TurnError::Failed(format!("The budget of ${:.2} is used up.", budget.limit())));
        }
        if !self.warned && self.budgets.iter().any(|budget| budget.is_low()) {
            self.warned = true;
            let text = "The budget for this work is almost used up. Bring it to a good end now, and say what is left \
                        to do.";
            self.append(Message::notice(text), None);
        }
        Ok(())
    }

    fn stop_when_stuck(&mut self, advice: Advice) -> Result<(), TurnError> {
        match advice {
            Advice::GoOn => {}
            Advice::Warn => self.append(
                Message::notice(
                    "You are repeating the same calls with the same results. Try something else, or finish with what \
                     you have and say what is missing.",
                ),
                None,
            ),
            Advice::Stop => {
                return Err(TurnError::Failed("Stopped, because it kept repeating the same calls.".to_owned()));
            }
        }
        Ok(())
    }

    fn start_segment(&mut self, reason: SegmentReason, messages: Vec<Message>) {
        self.emit(AgentEvent::SegmentStarted {
            reason,
            system: self.system.clone(),
            tools: self.tools.specs().to_vec(),
            messages: messages.clone(),
        });
        self.messages = messages;
        self.recorded = true;
        self.context.used = self.estimate_all();
    }

    fn estimate_all(&self) -> u64 {
        let tools: usize =
            self.tools.specs().iter().map(|tool| tool.description.len() + tool.parameters.to_string().len()).sum();
        (self.system.len() + tools) as u64 / 4 + self.messages.iter().map(estimate).sum::<u64>()
    }

    /// Starts over with a summary of the conversation so far.
    async fn compact(&mut self, cancel: &CancellationToken) -> Result<(), TurnError> {
        if self.messages.is_empty() {
            return Ok(());
        }
        self.emit(AgentEvent::Compacting);
        let mut messages = self.messages.clone();
        messages.push(compact::request());
        let (system, model) = (self.system.clone(), self.model.model.clone());
        let mut summary = match self.request(&system, &messages, self.tools.clone(), cancel).await? {
            Ok(completion) => compact::parse(&completion.message.text),
            Err(LlmError::ContextTooLong(_) | LlmError::Rejected(_)) => None,
            Err(error) => return Err(TurnError::Failed(describe(&error))),
        };
        if summary.is_none() {
            let (system, messages) = compact::transcript_request(&self.messages, model.context);
            summary = match self.request(&system, &messages, ToolSet::default(), cancel).await? {
                Ok(completion) => compact::parse(&completion.message.text),
                Err(error) => return Err(TurnError::Failed(describe(&error))),
            };
        }
        let Some(summary) = summary else {
            return Err(TurnError::Failed("The conversation is too long and could not be summarized.".to_owned()));
        };
        if !summary.facts.is_empty() {
            self.emit(AgentEvent::Learned { facts: summary.facts });
        }
        let messages = vec![compact::continuation(&summary.text, &self.messages)];
        self.system = (self.build_system)();
        self.start_segment(SegmentReason::Compacted, messages);
        self.report_usage();
        Ok(())
    }

    /// One request whose answer is not shown.
    async fn request(
        &mut self,
        system: &str,
        messages: &[Message],
        tools: ToolSet,
        cancel: &CancellationToken,
    ) -> Result<Result<Completion, LlmError>, TurnError> {
        let request = LlmRequest {
            model: &self.model.model,
            system,
            messages,
            tools: tools.specs(),
            effort: self.model.effort,
            max_tokens: self.model.max_tokens,
            temperature: self.model.temperature,
        };
        let mut ignore = |_| {};
        let result = tokio::select! {
            result = self.model.retry.complete(&*self.model.client, &request, &mut ignore) => result,
            () = cancel.cancelled() => return Err(TurnError::Interrupted),
        };
        if let Ok(completion) = &result {
            self.count(completion.usage);
        }
        Ok(result)
    }

    fn take_input(&mut self) {
        let (inbox, effort, model, goal) = {
            let mut state = self.shared().state();
            (std::mem::take(&mut state.inbox), state.effort.take(), state.model.take(), state.goal.take())
        };
        if let Some(model) = model {
            self.context.window = model.model.context;
            self.model = model;
        }
        if let Some(effort) = effort {
            self.model.effort = effort;
        }
        if let Some(objective) = goal {
            let goal = objective.map(|objective| Goal { objective, status: GoalStatus::Active });
            self.goal.clone_from(&goal);
            self.emit(AgentEvent::GoalChanged { goal: goal.clone() });
            if let Some(Goal { objective, .. }) = goal {
                self.append(Message::notice(format!("{GOAL}\n\n{objective}")), None);
            }
        }
        for input in inbox {
            match input {
                Input::User { text, source } => self.append(Message::User { text }, Some(source)),
                Input::Notice { text, .. } => self.append(Message::Notice { text }, None),
            }
        }
    }

    async fn ask_model(&mut self, cancel: &CancellationToken) -> Result<Completion, TurnError> {
        match self.ask_once(cancel).await {
            Err(LlmError::ContextTooLong(_)) => {
                // The estimate was off, or the model has less room than we know.
                self.compact(cancel).await?;
                self.ask_once(cancel).await
            }
            result => result,
        }
        .map_err(|error| TurnError::Failed(describe(&error)))?
        .ok_or(TurnError::Interrupted)
    }

    /// Returns `None` when the user interrupts.
    async fn ask_once(&mut self, cancel: &CancellationToken) -> Result<Option<Completion>, LlmError> {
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
        if let Some(result) = result {
            let completion = result?;
            self.count(completion.usage);
            self.context.used = completion.usage.input + completion.usage.output;
            self.report_usage();
            return Ok(Some(completion));
        }
        if !partial.trim().is_empty() {
            self.append(Message::Assistant(AssistantMessage { text: partial, ..Default::default() }), None);
        }
        self.append(Message::notice("The user interrupted your response."), None);
        Ok(None)
    }

    fn count(&mut self, usage: Usage) {
        self.usage += usage;
        if let Some(price) = self.model.model.price {
            let cost = usage.cost(&price);
            *self.cost.get_or_insert_default() += cost;
            for budget in &self.budgets {
                budget.spend(cost);
            }
        }
    }

    fn report_usage(&self) {
        self.emit(AgentEvent::UsageChanged { total: self.usage, cost: self.cost, context: self.context });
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
    async fn run_tools(
        &mut self,
        calls: &[ToolCall],
        cancel: &CancellationToken,
    ) -> Result<(Vec<ToolResult>, Option<Finish>), TurnError> {
        let calls: Vec<PlannedCall> = calls.iter().map(|call| self.plan(call.clone())).collect();
        let mut results = Vec::with_capacity(calls.len());
        let mut finish = None;
        let mut remaining = calls.as_slice();
        while !remaining.is_empty() {
            let (group, rest) = remaining.split_at(independent(remaining));
            for (result, finished) in join_all(group.iter().map(|call| self.run_tool(call, cancel))).await {
                results.push(result);
                finish = finished.or(finish);
            }
            remaining = rest;
        }
        self.append(Message::ToolResults { results: results.clone() }, None);
        if cancel.is_cancelled() { Err(TurnError::Interrupted) } else { Ok((results, finish)) }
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
        let host = Host { bus: self.bus.clone(), handle: self.handle.clone() };
        let mut context = ToolContext::new(self.handle.id.clone(), self.directory.clone()).with_host(Arc::new(host));
        context.call_id.clone_from(&call.id);
        context
    }

    async fn run_tool(&self, planned: &PlannedCall, cancel: &CancellationToken) -> (ToolResult, Option<Finish>) {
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
        let output =
            outcome.unwrap_or_else(|ToolError(text)| ToolOutput { text, is_error: true, ..Default::default() });
        self.emit(AgentEvent::ToolFinished {
            call_id: call.id.clone(),
            name: call.name.clone(),
            output: output.text.clone(),
            is_error: output.is_error,
            duration_ms: started.elapsed().as_millis() as u64,
            changes: output.changes,
        });
        (result(call, &output.text, output.is_error), output.finish)
    }

    async fn permit_and_run(&self, planned: &PlannedCall) -> Result<ToolOutput, ToolError> {
        let actions = planned.actions.clone()?;
        match self.gate.check(&planned.call.name, &actions).await {
            Verdict::Allow => {}
            Verdict::Deny { reason } => return Err(ToolError(format!("Not allowed: {reason}"))),
            Verdict::Ask { reason, session } => self.ask_user(&planned.call, actions, reason, session).await?,
        }
        let tool = self.tools.get(&planned.call.name).ok_or("The tool is gone.")?;
        tool.run(planned.call.arguments.clone(), &planned.context).await
    }

    async fn ask_user(
        &self,
        call: &ToolCall,
        actions: Vec<Action>,
        reason: String,
        session: String,
    ) -> Result<(), ToolError> {
        if self.approvals == Approvals::Refuse {
            return Err(ToolError(format!("Not allowed: {reason} Nobody is available to approve this.")));
        }
        let _turn = self.shared().asking.lock().await;
        // An answer to the previous question may cover this one too.
        if self.gate.check(&call.name, &actions).await == Verdict::Allow {
            return Ok(());
        }

        let id = call.id.clone();
        let request = ApprovalRequest { call_id: id.clone(), tool: call.name.clone(), actions, reason, session };
        let (sender, answer) = oneshot::channel();
        self.shared().state().approvals.insert(id.clone(), sender);
        let _forget = Forget { shared: self.shared(), id: &id };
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

    fn append(&mut self, message: Message, source: Option<InputSource>) {
        // The provider counted its own answers.
        if !matches!(message, Message::Assistant(_)) {
            self.context.used += estimate(&message);
        }
        self.messages.push(message.clone());
        self.emit(AgentEvent::Appended { message, source });
    }

    fn emit(&self, event: AgentEvent) {
        self.bus.emit(&self.handle.id, event);
    }
}

struct PlannedCall {
    call: ToolCall,
    context: ToolContext,
    actions: Result<Vec<Action>, ToolError>,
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
