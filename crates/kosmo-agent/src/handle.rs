use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use futures_util::future::BoxFuture;
use kosmo_llm::Effort;
use tokio::sync::{Mutex as AsyncMutex, Notify, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
    AgentCommand, AgentEvent, AgentId, Answer, Decision, EventBus, InputSource, ModelChoice, Question, ToolHost,
};

/// Controls a running agent. Cheap to clone.
#[derive(Clone)]
pub struct AgentHandle {
    pub(crate) id: AgentId,
    pub(crate) shared: Arc<Shared>,
}

#[derive(Default)]
pub(crate) struct Shared {
    state: Mutex<State>,
    pub wake: Notify,
    /// Lets one question reach the user at a time.
    pub asking: Arc<AsyncMutex<()>>,
}

#[derive(Default)]
pub(crate) struct State {
    pub inbox: VecDeque<Input>,
    pub approvals: HashMap<String, oneshot::Sender<Decision>>,
    pub questions: HashMap<String, oneshot::Sender<Option<Answer>>>,
    /// Cancels the running turn.
    pub turn: Option<CancellationToken>,
    pub effort: Option<Effort>,
    pub model: Option<ModelChoice>,
    pub compact: bool,
    /// Set by the user: a new goal, or none any more.
    pub goal: Option<Option<String>>,
    pub paused: bool,
    pub closing: bool,
}

pub(crate) enum Input {
    User { text: String, source: InputSource },
    Notice { text: String, wakes: bool },
}

impl State {
    /// Whether somebody said something that needs an answer.
    pub fn has_input(&self) -> bool {
        self.inbox.iter().any(|input| !matches!(input, Input::Notice { wakes: false, .. }))
    }
}

impl Shared {
    pub fn new(asking: Arc<AsyncMutex<()>>) -> Self {
        Self { asking, ..Self::default() }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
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
            AgentCommand::Submit { text, source } => state.inbox.push_back(Input::User { text, source }),
            AgentCommand::Notify { text } => state.inbox.push_back(Input::Notice { text, wakes: true }),
            AgentCommand::Mention { text } => state.inbox.push_back(Input::Notice { text, wakes: false }),
            AgentCommand::Interrupt => {
                if let Some(turn) = &state.turn {
                    turn.cancel();
                }
            }
            // The turn may have been interrupted before its question is answered.
            AgentCommand::ResolveApproval { id, decision } => {
                if let Some(waiting) = state.approvals.remove(&id) {
                    let _ = waiting.send(decision);
                }
            }
            AgentCommand::Answer { id, answer } => {
                if let Some(waiting) = state.questions.remove(&id) {
                    let _ = waiting.send(answer);
                }
            }
            AgentCommand::Compact => state.compact = true,
            AgentCommand::SetEffort(effort) => state.effort = Some(effort),
            AgentCommand::Pause => state.paused = true,
            AgentCommand::Continue => state.paused = false,
            AgentCommand::SetGoal(goal) => state.goal = Some(goal),
            AgentCommand::Close => state.closing = true,
        }
        drop(state);
        self.shared.wake.notify_one();
    }

    pub fn submit(&self, text: impl Into<String>, source: InputSource) {
        self.send(AgentCommand::Submit { text: text.into(), source });
    }

    /// Uses another model from the next request on.
    pub fn set_model(&self, model: ModelChoice) {
        self.shared.state().model = Some(model);
    }

    /// Whether a turn is running right now.
    pub fn is_working(&self) -> bool {
        self.shared.state().turn.is_some()
    }

    /// Whether there is anything left to do.
    pub fn is_busy(&self) -> bool {
        let state = self.shared.state();
        state.turn.is_some() || state.has_input() || state.compact || matches!(state.goal, Some(Some(_)))
    }
}

/// What tools can reach of their agent.
pub(crate) struct Host {
    pub bus: EventBus,
    pub handle: AgentHandle,
}

impl ToolHost for Host {
    fn emit(&self, event: AgentEvent) {
        self.bus.emit(&self.handle.id, event);
    }

    fn notify(&self, text: String) {
        self.handle.send(AgentCommand::Notify { text });
    }

    fn ask(&self, question: Question) -> BoxFuture<'_, Option<Answer>> {
        Box::pin(async move {
            let shared = &self.handle.shared;
            let _turn = shared.asking.lock().await;
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let id = format!("question_{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
            let (sender, answer) = oneshot::channel();
            shared.state().questions.insert(id.clone(), sender);
            let _forget = Forget { shared, id: &id };
            self.emit(AgentEvent::QuestionAsked { id: id.clone(), question });
            let answer = answer.await.ok().flatten();
            self.emit(AgentEvent::QuestionAnswered { id: id.clone(), answer: answer.clone() });
            answer
        })
    }
}

/// Withdraws a question when the turn ends before it is answered.
pub(crate) struct Forget<'a> {
    pub shared: &'a Shared,
    pub id: &'a str,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.approvals.remove(self.id);
        state.questions.remove(self.id);
    }
}
