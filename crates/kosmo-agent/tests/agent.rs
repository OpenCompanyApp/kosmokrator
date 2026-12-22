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
    Effort, LlmError, Message, RetryPolicy, StopReason, ToolSpec,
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
        let finish = match arguments["finish"].as_str() {
            Some("turn") => Some(Finish::Turn),
            Some("goal") => Some(Finish::Goal(GoalStatus::Reached)),
            _ => None,
        };
        Ok(ToolOutput { text: format!("ran {}", arguments["n"]), finish, ..Default::default() })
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
        Verdict::Ask { reason: "It writes.".into(), session: "all writes".into() }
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
    seen: Vec<Envelope>,
}

impl Session {
    fn new(steps: impl IntoIterator<Item = Step>, gate: Arc<dyn Gate>, approvals: Approvals) -> Self {
        Self::configured(steps, |config| {
            config.gate = gate;
            config.approvals = approvals;
        })
    }

    fn configured(steps: impl IntoIterator<Item = Step>, configure: impl FnOnce(&mut AgentConfig)) -> Self {
        let llm = Arc::new(ScriptedLlm::new(steps));
        let probe = Arc::new(Probe::default());
        let bus = EventBus::default();
        let events = bus.subscribe();
        let choice = ModelChoice {
            client: llm.clone(),
            model: Arc::new(model()),
            effort: Effort::High,
            max_tokens: None,
            temperature: None,
            retry: RetryPolicy { max_attempts: Some(3) },
        };
        let tools = ToolSet::new([probe.clone() as Arc<dyn Tool>]);
        let mut config =
            AgentConfig::new(AgentId::main(), Arc::new(|| "system".into()), choice, tools, Arc::new(AllowAll));
        config.directory = PathBuf::from("/project");
        configure(&mut config);
        Self { agent: Agent::spawn(config, bus), llm, probe, events, seen: Vec::new() }
    }

    fn allowing(steps: impl IntoIterator<Item = Step>) -> Self {
        Self::new(steps, Arc::new(AllowAll), Approvals::Ask)
    }

    async fn until(&mut self, wanted: impl Fn(&AgentEvent) -> bool) -> Vec<AgentEvent> {
        let mut seen = Vec::new();
        loop {
            let envelope = timeout(Duration::from_secs(600), self.events.recv()).await.expect("no event").unwrap();
            seen.push(envelope.event.clone());
            self.seen.push((*envelope).clone());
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

/// Notices, questions and tasks through the tool host.
struct Asks;

#[async_trait]
impl Tool for Asks {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: "asks".into(), description: String::new(), parameters: json!({"type": "object"}) }
    }

    fn actions(&self, _: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        Ok(Vec::new())
    }

    async fn run(&self, _: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let task = Task { title: "Ask".into(), status: TaskStatus::InProgress };
        context.emit(AgentEvent::TasksChanged { tasks: vec![task] });
        let question = Question { text: "Which?".into(), options: Vec::new(), multiple: false };
        let answer = context.ask(question).await;
        let host = context.host();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            host.notify("The build has finished.".into());
        });
        Ok(answer.map_or("no answer".to_owned(), |answer| answer.0).into())
    }
}

#[tokio::test(start_paused = true)]
async fn tools_ask_and_wake_an_idle_agent() {
    let mut session = Session::configured([call([("asks", json!({}))]), say("ok"), say("good")], |config| {
        config.tools = ToolSet::new([Arc::new(Asks) as Arc<dyn Tool>]);
    });
    session.agent.submit("go", InputSource::Terminal);
    let events = session.until(|event| matches!(event, AgentEvent::QuestionAsked { .. })).await;
    let Some(AgentEvent::QuestionAsked { id, .. }) = events.last() else { unreachable!() };
    session.agent.send(AgentCommand::Answer { id: id.clone(), answer: Some(Answer("This".into())) });
    session.finish().await;
    session.finish().await;
    let requests = session.llm.requests();
    assert_eq!(outputs(&requests[1].messages[2]), [("This".into(), false)]);
    assert_eq!(requests[2].messages.last(), Some(&Message::notice("The build has finished.")));
    let restored = Conversation::replay(&session.seen, &AgentId::main());
    assert_eq!(restored.tasks[0].title, "Ask");
}

#[tokio::test(start_paused = true)]
async fn sessions_go_on_where_they_stopped() {
    let mut first = Session::allowing([say("one"), call([("probe", json!({"n": 1, "sleep": 500}))])]);
    first.turn("go").await;
    first.agent.submit("more", InputSource::Terminal);
    first.until(|event| matches!(event, AgentEvent::ToolStarted { .. })).await;
    let restored = Conversation::replay(&first.seen, &AgentId::main());
    assert_eq!(restored.usage.input, 2000);
    assert!(outputs(restored.messages.last().unwrap())[0].0.contains("session ended"));

    // The same system prompt and tools: the conversation simply goes on.
    let conversation = restored.clone();
    let mut same = Session::configured([say("back")], |config| config.conversation = Some(conversation));
    let (_, events) = same.turn("again").await;
    assert!(!events.iter().any(|event| matches!(event, AgentEvent::SegmentStarted { .. })));
    assert_eq!(same.llm.requests()[0].messages[..5], restored.messages[..]);

    let mut changed = Session::configured([say("back")], |config| {
        config.conversation = Some(restored);
        config.system = Arc::new(|| "new".into());
    });
    let (_, events) = changed.turn("again").await;
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::SegmentStarted { reason: SegmentReason::Resumed, system, .. } if system == "new"
    )));
}

const SUMMARY: &str = "<summary>We are halfway through the work.</summary><facts>[{\"kind\":\"project\",\
    \"title\":\"Build\",\"content\":\"Uses make.\"}]</facts>";

#[tokio::test(start_paused = true)]
async fn long_conversations_are_summarized() {
    let mut full = say("nearly full").unwrap();
    full.usage.input = 80_000;
    let mut session = Session::allowing([Ok(full), say(SUMMARY), say("on it")]);
    session.turn("build the thing").await;
    let (outcome, events) = session.turn("go on").await;
    assert_eq!(outcome, TurnOutcome::Completed);
    let requests = session.llm.requests();
    assert_eq!(
        requests[1].messages[..3],
        [
            requests[0].messages[0].clone(),
            Message::Assistant(kosmo_llm::AssistantMessage { text: "nearly full".into(), ..Default::default() }),
            Message::user("go on"),
        ]
    );
    assert_eq!(requests[1].tools, ["probe"], "the cached start of the conversation stays the same");
    let [Message::Notice { text }] = &requests[2].messages[..] else { panic!("{:?}", requests[2].messages) };
    assert!(text.contains("halfway") && text.contains("build the thing") && text.contains("go on"));
    assert!(events.iter().any(|event| matches!(event, AgentEvent::Learned { facts } if facts[0].title == "Build")));

    let restored = Conversation::replay(&session.seen, &AgentId::main());
    assert_eq!(restored.messages.len(), 2);
    assert_eq!(restored.usage.input, 80_000 + 2000);
}

#[tokio::test(start_paused = true)]
async fn a_conversation_that_no_longer_fits_is_summarized_from_its_transcript() {
    let too_long = || Err(LlmError::ContextTooLong("too long".into()));
    let mut session = Session::allowing([too_long(), too_long(), say(SUMMARY), say("on it")]);
    assert_eq!(session.turn("go").await.0, TurnOutcome::Completed);
    let requests = session.llm.requests();
    assert!(requests[2].tools.is_empty() && requests[2].system.contains("summarize"));

    // Asking for it while idle.
    session.llm.push(say(SUMMARY));
    session.agent.send(AgentCommand::Compact);
    assert_eq!(session.finish().await.0, TurnOutcome::Completed);
    session.llm.push(say("nothing"));
    session.agent.send(AgentCommand::Compact);
    session.llm.push(say("nope"));
    assert!(matches!(session.finish().await.0, TurnOutcome::Failed { .. }), "nothing is lost without a summary");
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

fn failed(events: &[AgentEvent]) -> &str {
    match events.last() {
        Some(AgentEvent::TurnFinished { outcome: TurnOutcome::Failed { error } }) => error,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_can_end_the_turn() {
    let mut session = Session::allowing([call([("probe", json!({"finish": "turn"}))]), say("not asked")]);
    session.agent.submit("go", InputSource::Terminal);
    session.finish().await;
    assert_eq!(session.llm.requests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_goal_keeps_the_agent_going() {
    let steps = [
        say("I looked at it."),
        call([("probe", json!({"n": 1}))]),
        call([("probe", json!({"finish": "goal"}))]),
        say("Reached."),
        say("Nothing"),
        say("more"),
        say("to do."),
    ];
    let mut session = Session::allowing(steps);
    session.agent.send(AgentCommand::SetGoal(Some("All green".into())));
    let events = session.finish().await.1;
    let status = |events: &[AgentEvent]| -> Vec<GoalStatus> {
        let goals = events.iter().filter_map(|event| match event {
            AgentEvent::GoalChanged { goal } => goal.as_ref(),
            _ => None,
        });
        goals.map(|goal| goal.status).collect()
    };
    assert_eq!(status(&events), [GoalStatus::Active, GoalStatus::Reached]);
    assert_eq!(session.llm.requests().len(), 4);

    // Without any progress it stops by itself.
    session.agent.send(AgentCommand::SetGoal(Some("More".into())));
    assert_eq!(status(&session.finish().await.1), [GoalStatus::Active, GoalStatus::Paused]);
    session.agent.send(AgentCommand::SetGoal(None));
    session.finish().await;
    assert_eq!(session.llm.requests().len(), 7, "taking back a goal needs no answer");
}

#[tokio::test(start_paused = true)]
async fn budgets_and_repetition_end_a_turn() {
    let look = || call([("probe", json!({"n": 1}))]);
    // One answer costs 0.002.
    let shared = Arc::new(Budget::new(0.005));
    let mut session = Session::configured((0..9).map(|_| look()), |config| config.budgets = vec![shared.clone()]);
    session.agent.submit("go", InputSource::Terminal);
    let events = session.finish().await.1;
    assert!(failed(&events).contains("budget"));
    let requests = session.llm.requests().len();
    assert!(shared.is_used_up() && requests < 9, "{requests}");

    let mut session = Session::configured((0..20).map(|_| look()), |config| config.stop_repetition = true);
    session.agent.submit("go", InputSource::Terminal);
    assert!(failed(&session.finish().await.1).contains("repeating"));
    assert_eq!(session.llm.requests().len(), 7);
}

#[tokio::test(start_paused = true)]
async fn a_paused_agent_waits() {
    let mut session = Session::allowing([say("late")]);
    session.agent.send(AgentCommand::Pause);
    session.agent.submit("go", InputSource::Terminal);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(session.llm.requests().len(), 0);
    session.agent.send(AgentCommand::Continue);
    session.finish().await;
    assert_eq!(session.llm.requests().len(), 1);
}
