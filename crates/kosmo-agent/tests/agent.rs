use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use kosmo_agent::*;
use kosmo_llm::{
    Effort, LlmError, Message, RetryPolicy, StopReason, ToolSpec, Usage,
    testing::{ScriptedLlm, Step, call, model, say},
};
use serde_json::{Value, json};
use tokio::{sync::mpsc::UnboundedReceiver, time::timeout};

/// Echoes, sleeps or fails, and tracks how many calls run at once.
#[derive(Default)]
struct Probe {
    running: AtomicUsize,
    most: AtomicUsize,
}

#[async_trait]
impl Tool for Probe {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: "probe".into(), description: String::new(), parameters: json!({"type": "object"}) }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        if arguments["bad"].is_string() {
            return Err("bad arguments".into());
        }
        Ok(arguments["write"].as_str().map(|path| Action::Write { path: context.resolve(path) }).into_iter().collect())
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(running, Ordering::SeqCst);
        context.progress("working");
        tokio::time::sleep(Duration::from_secs(arguments["sleep"].as_u64().unwrap_or(1))).await;
        self.running.fetch_sub(1, Ordering::SeqCst);
        assert!(arguments["panic"].is_null(), "asked to panic");
        Ok(format!("ran {}", arguments["n"]).into())
    }
}

/// Asks about every write until told to remember.
#[derive(Default)]
struct AskWrites(Mutex<bool>);

#[async_trait]
impl Gate for AskWrites {
    async fn check(&self, _: &str, actions: &[Action]) -> Verdict {
        if actions.is_empty() || *self.0.lock().unwrap() {
            return Verdict::Allow;
        }
        Verdict::Ask { reason: "It writes.".into() }
    }

    fn remember(&self, _: &ApprovalRequest) {
        *self.0.lock().unwrap() = true;
    }
}

struct Session {
    llm: Arc<ScriptedLlm>,
    probe: Arc<Probe>,
    agent: AgentHandle,
    events: UnboundedReceiver<Arc<Envelope>>,
}

impl Session {
    fn new(steps: impl IntoIterator<Item = Step>, gate: Arc<dyn Gate>, approvals: Approvals) -> Self {
        let llm = Arc::new(ScriptedLlm::new(steps));
        let probe = Arc::new(Probe::default());
        let bus = EventBus::default();
        let events = bus.subscribe();
        let config = AgentConfig {
            id: AgentId::main(),
            system: "system".into(),
            model: ModelChoice {
                client: llm.clone(),
                model: Arc::new(model()),
                effort: Effort::High,
                max_tokens: None,
                temperature: None,
                retry: RetryPolicy { max_attempts: Some(3) },
            },
            tools: ToolSet::new([probe.clone() as Arc<dyn Tool>]),
            gate,
            approvals,
            directory: PathBuf::from("/project"),
            messages: Vec::new(),
            usage: Usage::default(),
        };
        Self { agent: Agent::spawn(config, bus), llm, probe, events }
    }

    fn allowing(steps: impl IntoIterator<Item = Step>) -> Self {
        Self::new(steps, Arc::new(AllowAll), Approvals::Ask)
    }

    async fn until(&mut self, wanted: impl Fn(&AgentEvent) -> bool) -> Vec<AgentEvent> {
        let mut seen = Vec::new();
        loop {
            let envelope = timeout(Duration::from_secs(600), self.events.recv()).await.expect("no event").unwrap();
            seen.push(envelope.event.clone());
            if wanted(&envelope.event) {
                return seen;
            }
        }
    }

    async fn turn(&mut self, text: &str) -> (TurnOutcome, Vec<AgentEvent>) {
        self.agent.submit(text, InputSource::Terminal);
        self.finish().await
    }

    async fn finish(&mut self) -> (TurnOutcome, Vec<AgentEvent>) {
        let events = self.until(|event| matches!(event, AgentEvent::TurnFinished { .. })).await;
        let Some(AgentEvent::TurnFinished { outcome }) = events.last().cloned() else { unreachable!() };
        (outcome, events)
    }
}

fn outputs(message: &Message) -> Vec<(String, bool)> {
    let Message::ToolResults { results } = message else { panic!("not tool results: {message:?}") };
    results.iter().map(|result| (result.output.clone(), result.is_error)).collect()
}

#[tokio::test(start_paused = true)]
async fn a_turn_runs_tools_until_the_model_is_done() {
    let mut session =
        Session::allowing([call([("probe", json!({"n": 1})), ("probe", json!({"n": 2}))]), say("All done")]);
    let (outcome, events) = session.turn("go").await;
    assert_eq!(outcome, TurnOutcome::Completed);
    assert_eq!(session.probe.most.load(Ordering::SeqCst), 2, "independent calls run together");

    let requests = session.llm.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].messages[..1], requests[0].messages[..], "the conversation only grows");
    assert_eq!(outputs(&requests[1].messages[2]), [("ran 1".into(), false), ("ran 2".into(), false)]);

    let streamed: String = events
        .iter()
        .filter_map(|event| if let AgentEvent::TextDelta { text } = event { Some(&**text) } else { None })
        .collect();
    assert_eq!(streamed, "All done");
    let restored: Vec<Message> = events
        .iter()
        .filter_map(|event| if let AgentEvent::Appended { message, .. } = event { Some(message.clone()) } else { None })
        .collect();
    assert_eq!(restored[..3], requests[1].messages[..], "the events contain the whole conversation");
    let Some(AgentEvent::UsageChanged { total, cost, context }) =
        events.iter().rfind(|event| matches!(event, AgentEvent::UsageChanged { .. }))
    else {
        panic!("no usage")
    };
    assert_eq!((total.input, total.output), (2000, 200));
    assert_eq!(*cost, Some(0.004));
    assert_eq!(*context, ContextUse { used: 1100, window: 100_000 });
}

#[tokio::test(start_paused = true)]
async fn conflicting_calls_run_in_order() {
    let mut session = Session::allowing([
        call([("probe", json!({"n": 1, "write": "a"})), ("probe", json!({"n": 2, "write": "./a"}))]),
        say("ok"),
    ]);
    session.turn("go").await;
    assert_eq!(session.probe.most.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn problems_with_a_call_are_reported_to_the_model() {
    let broken = call([
        ("missing", json!({})),
        ("probe", json!({"bad": "x"})),
        ("probe", json!({"INVALID_JSON": "{\"n\""})),
        ("probe", json!({"panic": true})),
    ]);
    let mut session = Session::allowing([broken, say("ok")]);
    assert_eq!(session.turn("go").await.0, TurnOutcome::Completed);
    let results = outputs(&session.llm.requests()[1].messages[2]);
    assert!(results.iter().all(|(_, is_error)| *is_error), "{results:?}");
    assert!(results[0].0.contains("no tool called \"missing\""));
    assert_eq!(results[1].0, "bad arguments");
    assert!(results[2].0.contains("not a valid JSON object"));
    assert!(results[3].0.contains("crashed"));
}

#[tokio::test(start_paused = true)]
async fn asks_once_and_remembers() {
    let write = || call([("probe", json!({"n": 1, "write": "a"})), ("probe", json!({"n": 2, "write": "b"}))]);
    let mut session = Session::new([write(), say("ok")], Arc::new(AskWrites::default()), Approvals::Ask);
    session.agent.submit("go", InputSource::Terminal);
    let asked = session.until(|event| matches!(event, AgentEvent::ApprovalRequested { .. })).await;
    let Some(AgentEvent::ApprovalRequested { id, request }) = asked.last() else { unreachable!() };
    assert_eq!(request.actions, [Action::Write { path: "/project/a".into() }]);
    session.agent.send(AgentCommand::ResolveApproval { id: id.clone(), decision: Decision::AllowForSession });
    let (_, events) = session.finish().await;
    assert!(!events.iter().any(|event| matches!(event, AgentEvent::ApprovalRequested { .. })), "asked twice");
    assert_eq!(outputs(&session.llm.requests()[1].messages[2]).len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_reaches_the_model_with_the_reason() {
    let write = || call([("probe", json!({"write": "a"}))]);
    let mut session = Session::new([write(), say("ok")], Arc::new(AskWrites::default()), Approvals::Ask);
    session.agent.submit("go", InputSource::Terminal);
    session.until(|event| matches!(event, AgentEvent::ApprovalRequested { .. })).await;
    let decision = Decision::Deny { feedback: Some("use b".into()) };
    session.agent.send(AgentCommand::ResolveApproval { id: "call_0".into(), decision });
    session.finish().await;
    assert!(outputs(&session.llm.requests()[1].messages[2])[0].0.contains("use b"));

    let mut unattended = Session::new([write(), say("ok")], Arc::new(AskWrites::default()), Approvals::Refuse);
    unattended.turn("go").await;
    assert!(outputs(&unattended.llm.requests()[1].messages[2])[0].0.contains("Nobody is available"));
}

#[tokio::test(start_paused = true)]
async fn interrupting_keeps_a_valid_conversation() {
    let slow = call([("probe", json!({"n": 1, "sleep": 1})), ("probe", json!({"n": 2, "sleep": 500}))]);
    let mut session = Session::allowing([slow]);
    session.agent.submit("go", InputSource::Terminal);
    session.until(|event| matches!(event, AgentEvent::ToolFinished { .. })).await;
    session.agent.send(AgentCommand::Interrupt);
    assert_eq!(session.finish().await.0, TurnOutcome::Interrupted);

    // The next turn hangs in the model, because the script has ended.
    session.agent.submit("again", InputSource::Terminal);
    session.until(|event| matches!(event, AgentEvent::Appended { .. })).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    session.agent.send(AgentCommand::Interrupt);
    assert_eq!(session.finish().await.0, TurnOutcome::Interrupted);

    session.llm.push(say("fine"));
    assert_eq!(session.turn("third").await.0, TurnOutcome::Completed);
    let requests = session.llm.requests();
    let messages = &requests.last().unwrap().messages;
    let results = outputs(&messages[2]);
    assert_eq!(results[0], ("ran 1".into(), false));
    assert!(results[1].0.contains("Interrupted") && results[1].1);
    assert_eq!(messages[3], Message::user("again"));
    assert!(matches!(&messages[4], Message::Notice { .. }));
}

#[tokio::test(start_paused = true)]
async fn messages_join_the_running_turn() {
    let mut session = Session::allowing([call([("probe", json!({"n": 1}))]), say("ok")]);
    session.agent.submit("go", InputSource::Terminal);
    session.until(|event| matches!(event, AgentEvent::ToolStarted { .. })).await;
    session.agent.submit("also this", InputSource::Headless);
    session.finish().await;
    assert_eq!(session.llm.requests()[1].messages.last(), Some(&Message::user("also this")));
}

#[tokio::test(start_paused = true)]
async fn failures_end_the_turn_and_the_next_one_works() {
    let network = || Err(LlmError::Network("down".into()));
    let mut session = Session::allowing([network(), network(), network(), say("back")]);
    let (outcome, events) = session.turn("go").await;
    assert_eq!(outcome, TurnOutcome::Failed { error: "Network problem: down".into() });
    assert_eq!(events.iter().filter(|event| matches!(event, AgentEvent::Retrying { .. })).count(), 2);
    assert_eq!(session.turn("again").await.0, TurnOutcome::Completed);
}

#[tokio::test(start_paused = true)]
async fn a_cut_off_answer_does_not_run_its_calls() {
    let mut cut = call([("probe", json!({"n": 1}))]).unwrap();
    cut.stop = StopReason::MaxTokens;
    let mut session = Session::allowing([Ok(cut), say("ok")]);
    session.turn("go").await;
    assert_eq!(session.probe.most.load(Ordering::SeqCst), 0);
    assert!(outputs(&session.llm.requests()[1].messages[2])[0].0.contains("output limit"));
}

#[tokio::test(start_paused = true)]
async fn closing_waits_for_the_turn() {
    let mut session = Session::allowing([call([("probe", json!({"n": 1}))]), say("ok")]);
    session.agent.submit("go", InputSource::Terminal);
    session.agent.send(AgentCommand::Close);
    let events = session.until(|event| *event == AgentEvent::Closed).await;
    assert!(events.contains(&AgentEvent::TurnFinished { outcome: TurnOutcome::Completed }));
}

#[test]
fn events_round_trip_through_json() {
    let envelope = Envelope {
        seq: 3,
        at_ms: 1,
        agent: AgentId::main(),
        event: AgentEvent::Appended {
            message: Message::user("hi"),
            source: Some(InputSource::Agent(AgentId::new("a"))),
        },
    };
    let json = serde_json::to_string(&envelope).unwrap();
    assert!(json.contains("\"type\":\"appended\""), "{json}");
    assert_eq!(serde_json::from_str::<Envelope>(&json).unwrap(), envelope);
}
