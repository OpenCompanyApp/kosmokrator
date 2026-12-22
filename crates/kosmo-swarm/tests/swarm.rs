use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use kosmo_agent::*;
use kosmo_llm::{
    Effort, Message, RetryPolicy, ToolSpec,
    testing::{ScriptedLlm, Step, call, model, say},
};
use kosmo_swarm::*;
use serde_json::{Value, json};
use tokio::{sync::mpsc::UnboundedReceiver, time::timeout};

/// Writes a file, after a while.
#[derive(Default)]
struct Write {
    running: AtomicUsize,
    most: AtomicUsize,
}

#[async_trait]
impl Tool for Write {
    fn spec(&self) -> ToolSpec {
        ToolSpec { name: "write".into(), description: String::new(), parameters: json!({"type": "object"}) }
    }

    fn actions(&self, _: &Value, _: &ToolContext) -> Result<Vec<Action>, ToolError> {
        Ok(Vec::new())
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(running, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(arguments["ms"].as_u64().unwrap_or(20))).await;
        self.running.fetch_sub(1, Ordering::SeqCst);
        let path = context.resolve(arguments["path"].as_str().unwrap());
        fs::write(&path, arguments["text"].as_str().unwrap()).unwrap();
        let change = FileChange { path, kind: ChangeKind::Changed, diff: String::new(), added: 1, removed: 0 };
        Ok(ToolOutput { text: "written".into(), changes: vec![change], ..Default::default() })
    }
}

fn write(path: &str, text: &str) -> Step {
    call([("write", json!({"path": path, "text": text}))])
}

fn report(success: bool, result: &str) -> Step {
    call([("report", json!({"success": success, "result": result}))])
}

fn agents(agents: Value) -> Step {
    call([("agent", json!({"agents": agents}))])
}

fn background(agents: Value) -> Step {
    call([("agent", json!({"agents": agents, "background": true}))])
}

/// Every agent follows its own script.
#[derive(Default)]
struct Scripts {
    scripts: Mutex<HashMap<String, Arc<ScriptedLlm>>>,
    write: Arc<Write>,
    /// Who got which folder and whether it could only read.
    built: Mutex<Vec<(String, PathBuf, bool)>>,
}

impl Scripts {
    fn llm(&self, id: &str) -> Arc<ScriptedLlm> {
        self.scripts.lock().unwrap().entry(id.to_owned()).or_default().clone()
    }

    fn script(&self, id: &str, steps: impl IntoIterator<Item = Step>) {
        steps.into_iter().for_each(|step| self.llm(id).push(step));
    }

    fn config(&self, id: AgentId, mut tools: Vec<Arc<dyn Tool>>) -> AgentConfig {
        let choice = ModelChoice {
            client: self.llm(id.as_str()),
            model: Arc::new(model()),
            effort: Effort::High,
            max_tokens: None,
            temperature: None,
            retry: RetryPolicy { max_attempts: Some(1) },
        };
        tools.push(self.write.clone());
        AgentConfig::new(id, Arc::new(|| "system".into()), choice, ToolSet::new(tools), Arc::new(AllowAll))
    }

    /// Everything an agent was ever told.
    fn heard(&self, id: &str) -> String {
        self.llm(id).requests().last().map(|request| format!("{:#?}", request.messages)).unwrap_or_default()
    }
}

struct Factories(Arc<Scripts>);

impl Factory for Factories {
    fn build(&self, order: Order<'_>) -> Result<AgentConfig, String> {
        let entry = (order.id.to_string(), order.directory.clone(), order.read_only);
        self.0.built.lock().unwrap().push(entry);
        let mut config = self.0.config(order.id, order.tools);
        config.directory = order.directory;
        Ok(config)
    }

    fn check_model(&self, model: &str) -> Result<(), String> {
        if model == "none" { Err("There is no model none.".into()) } else { Ok(()) }
    }
}

#[derive(Default)]
struct Record(Mutex<Vec<Envelope>>);

impl Recorder for Record {
    fn record(&self, envelope: &Envelope) -> Result<(), String> {
        self.0.lock().unwrap().push(envelope.clone());
        Ok(())
    }
}

struct World {
    temp: tempfile::TempDir,
    scripts: Arc<Scripts>,
    record: Arc<Record>,
}

struct Running {
    swarm: Swarm,
    main: AgentHandle,
    events: UnboundedReceiver<Arc<Envelope>>,
    seen: Vec<Arc<Envelope>>,
}

fn git(folder: &Path, arguments: &[&str]) -> String {
    let identity = ["-c", "user.name=t", "-c", "user.email=t@localhost"];
    let output = Command::new("git").arg("-C").arg(folder).args(identity).args(arguments).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

impl World {
    fn new() -> Self {
        let world =
            Self { temp: tempfile::tempdir().unwrap(), scripts: Arc::default(), record: Arc::new(Record::default()) };
        fs::create_dir(world.project()).unwrap();
        fs::write(world.project().join("shared"), "one\n").unwrap();
        git(&world.project(), &["init", "-q"]);
        git(&world.project(), &["add", "."]);
        git(&world.project(), &["commit", "-qm", "first"]);
        world
    }

    fn project(&self) -> PathBuf {
        self.temp.path().join("project")
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.project().join(path)).unwrap_or_default()
    }

    fn copies(&self) -> usize {
        fs::read_dir(self.temp.path().join("copies")).map(Iterator::count).unwrap_or(0)
    }

    fn start(&self, change: impl FnOnce(&mut SwarmOptions)) -> Running {
        let earlier = self.record.0.lock().unwrap().clone();
        let bus = EventBus::recording(self.record.clone(), earlier.last().map_or(0, |envelope| envelope.seq));
        let events = bus.subscribe();
        let mut options = SwarmOptions {
            factory: Arc::new(Factories(self.scripts.clone())),
            bus: bus.clone(),
            roles: Roles::default(),
            directory: self.project(),
            copies: self.temp.path().join("copies"),
            session: "s".into(),
            concurrency: 10,
            max_depth: 3,
            read_only: false,
            isolate: true,
            always_verify: false,
            budgets: Vec::new(),
        };
        change(&mut options);
        let swarm = Swarm::new(options);
        let mut config = self.scripts.config(AgentId::main(), swarm.main_tools());
        config.directory = self.project();
        config.conversation = (!earlier.is_empty()).then(|| Conversation::replay(&earlier, &AgentId::main()));
        let main = Agent::spawn(config, bus);
        swarm.set_main(main.clone());
        swarm.restore(&earlier);
        Running { swarm, main, events, seen: Vec::new() }
    }
}

impl Running {
    async fn until(&mut self, wanted: impl Fn(&Envelope) -> bool) -> Arc<Envelope> {
        loop {
            let next = timeout(Duration::from_secs(30), self.events.recv()).await;
            let Ok(Some(envelope)) = next else {
                panic!("nothing happens any more: {:#?}", self.swarm.members());
            };
            self.seen.push(envelope.clone());
            if wanted(&envelope) {
                return envelope;
            }
        }
    }

    /// Until neither the main agent nor the swarm has anything to do.
    async fn finish(&mut self) {
        while self.main.is_busy() || self.swarm.is_active() {
            self.until(|envelope| {
                matches!(envelope.event, AgentEvent::TurnFinished { .. } | AgentEvent::StateChanged { .. })
            })
            .await;
        }
    }

    async fn run(&mut self, text: &str) {
        self.main.submit(text, InputSource::Terminal);
        self.finish().await;
    }

    fn info(&self, id: &str) -> MemberInfo {
        self.swarm.members().into_iter().find(|info| info.id.as_str() == id).expect("no such agent")
    }

    fn report(&self, id: &str) -> Report {
        self.info(id).report.expect("no report")
    }

    /// The states an agent went through.
    fn states(&self, id: &str) -> Vec<String> {
        let events = self.seen.iter().filter(|envelope| envelope.agent.as_str() == id);
        events
            .filter_map(|envelope| match &envelope.event {
                AgentEvent::StateChanged { state, detail } => {
                    Some(format!("{} {detail}", state.name()).trim().to_owned())
                }
                _ => None,
            })
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_five_agents_work_in_their_own_copies() {
    let world = World::new();
    let specs: Vec<Value> =
        (0..25).map(|n| json!({"id": format!("a{n}"), "task": format!("Write file {n}.")})).collect();
    for n in 0..25 {
        let slow = json!({"path": format!("file{n}"), "text": format!("{n}\n"), "ms": 300});
        let steps = [call([("write", slow)]), report(true, &format!("wrote {n}"))];
        world.scripts.script(&format!("a{n}"), steps);
    }
    world.scripts.script("main", [agents(json!(specs)), say("All done.")]);
    let mut running = world.start(|_| {});
    running.run("Write 25 files.").await;

    for n in 0..25 {
        assert_eq!(world.read(&format!("file{n}")), format!("{n}\n"));
    }
    let heard = world.scripts.heard("main");
    assert_eq!(heard.matches("status=\\\"done\\\"").count(), 25, "{heard}");
    assert!(heard.contains("wrote 24") && heard.contains("file24 (new, +1 -0)"));
    let most = world.scripts.write.most.load(Ordering::SeqCst);
    assert!((2..=10).contains(&most), "{most} at once");
    assert_eq!(world.copies(), 0);
    assert_eq!(git(&world.project(), &["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(&world.project(), &["diff", "--cached", "--name-only"]), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_wait_for_what_they_depend_on() {
    let world = World::new();
    world.scripts.script("first", [write("first", "1"), report(true, "the port is 81")]);
    world.scripts.script("broken", [report(false, "no idea")]);
    world.scripts.script("last", [write("last", "2"), say("used it")]);
    let specs = json!([
        {"id": "last", "task": "Use the port.", "depends_on": ["first", "broken"]},
        {"id": "first", "task": "Find the port.", "group": "ports"},
        {"id": "broken", "task": "Fail.", "group": "ports", "role": "explore"},
    ]);
    world.scripts.script("main", [agents(specs), say("ok")]);
    let mut running = world.start(|_| {});
    running.run("go").await;
    let heard = world.scripts.heard("last");
    assert!(heard.contains("the port is 81") && heard.contains("no idea"), "{heard}");
    assert!(running.states("last")[0].starts_with("waiting for first"), "{:?}", running.states("last"));
    let report = running.report("last");
    assert_eq!((report.state, report.text.as_str(), report.changes.len()), (AgentState::Done, "used it", 1));
    assert_eq!(running.report("broken").state, AgentState::Failed);
    let built = world.scripts.built.lock().unwrap().clone();
    assert!(built.contains(&("broken".into(), world.project(), true)));
    assert_eq!(world.read("first") + &world.read("last"), "12");
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_have_agents_and_one_place_is_enough() {
    let world = World::new();
    world.scripts.script("main", [background(json!([{"id": "lead", "task": "Lead."}])), say("started"), say("thanks")]);
    let own = json!([{"id": "own", "task": "Write."}]);
    let later = json!([{"id": "later", "task": "Write later."}]);
    world.scripts.script(
        "lead",
        [agents(own), background(later), report(true, "too early"), say("I wait."), report(true, "led")],
    );
    world.scripts.script("own", [write("own", "o"), report(true, "own done")]);
    world.scripts.script("later", [write("later", "l"), report(true, "later done")]);
    let mut running = world.start(|options| options.concurrency = 1);
    running.run("go").await;
    assert_eq!(world.read("own") + &world.read("later"), "ol");
    let heard = world.scripts.heard("lead");
    assert!(heard.contains("own done") && heard.contains("later done") && heard.contains("still working: later"));
    assert_eq!(running.report("lead").text, "led");
    assert_eq!(running.report("lead").changes.len(), 2);
    assert!(world.scripts.heard("main").contains("led"));
    assert_eq!(world.scripts.write.most.load(Ordering::SeqCst), 1);
    assert!(running.states("lead").contains(&"waiting for its agents".to_owned()));
}

#[tokio::test(flavor = "multi_thread")]
async fn conflicts_go_back_to_the_agent() {
    let world = World::new();
    let specs = json!([{"id": "a", "task": "A"}, {"id": "b", "task": "B"}]);
    world.scripts.script("main", [agents(specs), say("ok")]);
    for id in ["a", "b"] {
        let steps = [
            write("shared", &format!("{id}\n")),
            report(true, "changed"),
            write("shared", "a and b\n"),
            report(true, "solved"),
        ];
        world.scripts.script(id, steps);
    }
    let mut running = world.start(|_| {});
    running.run("go").await;
    assert_eq!(world.read("shared"), "a and b\n");
    let texts = [running.report("a").text, running.report("b").text];
    assert!(texts.contains(&"changed".to_owned()) && texts.contains(&"solved".to_owned()), "{texts:?}");
    let heard = world.scripts.heard("a") + &world.scripts.heard("b");
    assert!(heard.contains("- shared"));
}

#[tokio::test(flavor = "multi_thread")]
async fn work_is_checked_before_it_is_merged() {
    let world = World::new();
    world.scripts.script("main", [agents(json!([{"id": "a", "task": "Do it.", "verify": true}])), say("ok")]);
    world.scripts.script("a", [write("x", "bad"), report(true, "done"), write("x", "good"), report(true, "better")]);
    world.scripts.script("a-check-1", [write("x", "tried"), report(false, "x is bad")]);
    world.scripts.script("a-check-2", [report(true, "fine")]);
    let mut running = world.start(|options| options.concurrency = 1);
    running.run("go").await;
    assert_eq!(world.read("x"), "good");
    assert!(world.scripts.heard("a").contains("x is bad"));
    let heard = world.scripts.heard("a-check-1");
    assert!(heard.contains("Do it.") && heard.contains("- x (new, +1 -0)"), "{heard}");
    assert_eq!(running.report("a").text, "better");
    assert_eq!(world.copies(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn unmerged_work_is_kept_and_the_agent_can_go_on() {
    let world = World::new();
    world.scripts.script("main", [background(json!([{"id": "a", "task": "A"}])), say("ok"), say("I see"), say("good")]);
    world.scripts.script("a", [write("x", "half"), report(false, "stuck")]);
    let mut running = world.start(|_| {});
    running.run("go").await;
    let report_ = running.report("a");
    assert_eq!((report_.state, world.read("x").as_str()), (AgentState::Failed, ""));
    assert_eq!(git(&world.project(), &["show", &format!("{}:x", report_.unmerged.unwrap())]), "half");
    assert!(world.scripts.heard("main").contains("refs/kosmo/s/a"));

    world.scripts.script("a", [write("y", "rest"), report(true, "both")]);
    running.swarm.message(&AgentId::new("a"), "Go on.", InputSource::Terminal).unwrap();
    running.finish().await;
    assert_eq!(world.read("x") + &world.read("y"), "halfrest");
    assert!(world.scripts.heard("a").contains("Go on.") && world.scripts.heard("main").contains("both"));
    assert_eq!(world.copies(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_can_be_paused_and_stopped() {
    let world = World::new();
    let specs = json!([{"id": "a", "task": "A"}, {"id": "b", "task": "B"}]);
    world.scripts.script("main", [agents(specs), agents(json!([{"id": "c", "task": "C"}])), say("never")]);
    world.scripts.script("a", [write("a", "1"), write("a", "2"), report(true, "a")]);
    // These never end by themselves.
    world.scripts.script("b", [write("b", "1")]);
    world.scripts.script("c", [write("c", "1")]);
    let mut running = world.start(|options| options.concurrency = 1);
    running.main.submit("go", InputSource::Terminal);
    let (a, b) = (AgentId::new("a"), AgentId::new("b"));
    running.until(|envelope| envelope.agent == b && matches!(envelope.event, AgentEvent::Spawned { .. })).await;
    running.swarm.pause(&a);
    let wrote = |id: &'static str| {
        move |envelope: &Envelope| {
            envelope.agent.as_str() == id && matches!(envelope.event, AgentEvent::ToolFinished { .. })
        }
    };
    running.until(wrote("b")).await;
    assert_eq!(running.info("a").state, AgentState::Paused);
    running.swarm.stop(&b);
    running.swarm.resume(&a);
    // Interrupting the main agent also ends those it waits for.
    running.until(wrote("c")).await;
    running.main.send(AgentCommand::Interrupt);
    running.finish().await;
    assert_eq!(running.report("a").state, AgentState::Done);
    assert_eq!(running.report("b").state, AgentState::Cancelled);
    assert_eq!(running.report("c").state, AgentState::Cancelled);
    assert_eq!(world.read("a") + &world.read("b") + &world.read("c"), "2");
    assert_eq!(world.scripts.llm("main").remaining(), 1, "the main agent is not woken");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_budget_covers_the_agents_below() {
    let world = World::new();
    // Each answer costs $0.002.
    world.scripts.script("main", [agents(json!([{"id": "a", "task": "A", "budget": 0.005}])), say("ok")]);
    world.scripts.script("a", [agents(json!([{"id": "b", "task": "B", "role": "explore"}])), say("never")]);
    world.scripts.script("b", [write("/dev/null", ""), write("/dev/null", ""), say("never")]);
    let mut running = world.start(|_| {});
    running.run("go").await;
    assert!(running.report("b").text.contains("budget"), "{:?}", running.report("b"));
    assert!(running.report("a").text.contains("budget"), "{:?}", running.report("a"));
}

#[tokio::test(flavor = "multi_thread")]
async fn nonsense_is_refused() {
    let world = World::new();
    let running = world.start(|options| options.read_only = true);
    let try_ = |specs: Value| {
        let specs: Vec<Spec> = serde_json::from_value(specs).unwrap();
        running.swarm.spawn(&AgentId::main(), specs, true).unwrap_err()
    };
    let circle = json!([
        {"id": "a", "task": "x", "depends_on": ["b"]}, {"id": "b", "task": "x", "depends_on": ["a"]}
    ]);
    assert!(try_(circle).contains("wait for itself"));
    assert!(try_(json!([{"id": "a", "task": "x"}, {"id": "a", "task": "x"}])).contains("already"));
    assert!(try_(json!([{"id": "../x", "task": "x"}])).contains("no good id"));
    assert!(try_(json!([{"id": "main", "task": "x"}])).contains("already"));
    assert!(try_(json!([{"task": "x", "depends_on": ["y"]}])).contains("no such agent"));
    assert!(try_(json!([{"task": "x", "role": "king"}])).contains("explore, general"));
    assert!(try_(json!([{"task": "x", "role": "general"}])).contains("only read"));
    assert!(try_(json!([{"task": "x", "model": "none"}])).contains("no model"));
    assert!(running.swarm.members().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_git_writers_work_one_after_another() {
    let world = World::new();
    fs::remove_dir_all(world.project().join(".git")).unwrap();
    let specs = json!([{"id": "a", "task": "A"}, {"id": "b", "task": "B"}]);
    world.scripts.script("main", [agents(specs), say("ok")]);
    for id in ["a", "b"] {
        world.scripts.script(id, [write(id, id), write(id, id), report(true, "ok")]);
    }
    let mut running = world.start(|_| {});
    running.run("go").await;
    assert_eq!(world.scripts.write.most.load(Ordering::SeqCst), 1);
    assert_eq!(world.read("a") + &world.read("b"), "ab");
    assert_eq!(running.report("a").changes.len(), 1);
}

#[test]
fn a_swarm_goes_on_after_it_was_cut_off() {
    let runtime = || tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let world = World::new();
    let specs = json!([
        {"id": "done", "task": "D"}, {"id": "half", "task": "H"}, {"id": "next", "task": "N", "depends_on": ["half"]}
    ]);
    world.scripts.script("main", [background(specs), say("started"), say("one")]);
    world.scripts.script("done", [write("done", "d"), report(true, "first result")]);
    // The script ends here: it never gets its next answer.
    world.scripts.script("half", [write("half1", "h")]);
    let first = runtime();
    first.block_on(async {
        let mut running = world.start(|_| {});
        running.main.submit("go", InputSource::Terminal);
        running
            .until(|envelope| {
                envelope.agent.as_str() == "half"
                    && matches!(&envelope.event, AgentEvent::Appended { message: Message::ToolResults { .. }, .. })
            })
            .await;
        while world.scripts.llm("main").remaining() > 0 || running.main.is_busy() {
            running.until(|_| true).await;
        }
    });
    first.shutdown_background();
    assert!(!world.project().join("half1").exists());

    world.scripts.script("half", [write("half2", "h"), report(true, "whole")]);
    world.scripts.script("next", [report(true, "next result")]);
    world.scripts.script("main", [say("two"), say("three")]);
    runtime().block_on(async {
        let mut running = world.start(|_| {});
        assert_eq!(running.info("done").state, AgentState::Done);
        running.finish().await;
        assert_eq!(running.report("next").text, "next result");
        let heard = world.scripts.heard("main");
        assert_eq!(heard.matches("first result").count(), 1, "{heard}");
        assert!(heard.contains("go on with their work") && heard.contains("half, next"), "{heard}");
        assert!(heard.contains("whole") && heard.contains("next result"));
        let heard = world.scripts.heard("half");
        assert!(heard.contains("KosmoKrator was restarted") && heard.contains("half1"), "{heard}");
        assert!(world.scripts.heard("next").contains("whole"));
    });
    assert_eq!(world.read("half1") + &world.read("half2"), "hh");
    assert_eq!(world.copies(), 0);

    // A report that was not delivered arrives the next time.
    let mut events = world.record.0.lock().unwrap();
    let last = events.iter().rposition(|envelope| {
        matches!(&envelope.event, AgentEvent::Appended { message: Message::Notice { text }, .. } if text.contains("next result"))
    });
    events.truncate(last.unwrap());
    drop(events);
    world.scripts.script("main", [say("four")]);
    runtime().block_on(async {
        let mut running = world.start(|_| {});
        running.finish().await;
        assert_eq!(world.scripts.heard("main").matches("next result").count(), 1);
    });
}
