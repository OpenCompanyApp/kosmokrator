//! Runs the real binary against a scripted provider.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::mpsc::{Receiver, channel},
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use tempfile::TempDir;

/// Answers one request after another and passes on what it was asked.
struct Provider {
    url: String,
    requests: Receiver<Value>,
}

enum Reply {
    Say(&'static str),
    Call(&'static str, Value),
    Status(u16, &'static str),
    Hang,
}

impl Provider {
    fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sender, requests) = channel();
        thread::spawn(move || {
            let mut open = Vec::new();
            for reply in replies {
                let (stream, _) = listener.accept().unwrap();
                sender.send(read_request(&stream)).unwrap();
                open.extend(answer(stream, reply));
            }
            thread::sleep(Duration::from_secs(60));
        });
        Self { url, requests }
    }

    /// Answers any number of requests at once, each by what it says.
    fn answering(reply: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sender, requests) = channel();
        let reply = std::sync::Arc::new(reply);
        thread::spawn(move || {
            while let Ok((stream, _)) = listener.accept() {
                let (sender, reply) = (sender.clone(), reply.clone());
                thread::spawn(move || {
                    let request = read_request(&stream);
                    let reply = reply(&request);
                    let _ = sender.send(request);
                    let _open = answer(stream, reply);
                });
            }
        });
        Self { url, requests }
    }

    fn request(&self) -> Value {
        self.requests.recv_timeout(Duration::from_secs(20)).expect("a request")
    }
}

/// Returns the connection when it has to stay open.
fn answer(mut stream: TcpStream, reply: Reply) -> Option<TcpStream> {
    match reply {
        Reply::Say(text) => stream_events(&mut stream, &[json!({"content": text})], "stop"),
        Reply::Call(name, arguments) => {
            // Arguments arrive in pieces, as they do from real providers.
            let arguments = arguments.to_string();
            let (start, end) = arguments.split_at(arguments.len() / 2);
            let call = |delta: Value| json!({"tool_calls": [delta]});
            let deltas = [
                call(json!({"index": 0, "id": "c1", "function": {"name": name, "arguments": start}})),
                call(json!({"index": 0, "function": {"arguments": end}})),
            ];
            stream_events(&mut stream, &deltas, "tool_calls");
        }
        Reply::Status(status, body) => {
            let length = body.len();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\ncontent-length: {length}\r\nretry-after: 0\r\nconnection: close\r\n\r\n{body}"
            )
            .unwrap();
        }
        Reply::Hang => return Some(stream),
    }
    None
}

fn read_request(stream: &TcpStream) -> Value {
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

fn stream_events(stream: &mut TcpStream, deltas: &[Value], finish: &str) {
    write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").unwrap();
    for delta in deltas {
        write!(stream, "data: {}\n\n", json!({"choices": [{"index": 0, "delta": delta}]})).unwrap();
    }
    let end = json!({
        "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
        "usage": {"prompt_tokens": 100, "completion_tokens": 10},
    });
    write!(stream, "data: {end}\n\ndata: [DONE]\n\n").unwrap();
}

struct Setup {
    folder: TempDir,
    provider: Provider,
}

impl Setup {
    fn new(replies: Vec<Reply>) -> Self {
        Self::with(Provider::start(replies))
    }

    fn with(provider: Provider) -> Self {
        // Not in the temporary folder, which commands may change.
        let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        fs::create_dir(folder.path().join("project")).unwrap();
        let project = folder.path().join("project");
        assert!(Command::new("git").args(["init", "-q"]).arg(project).status().unwrap().success());
        Self { folder, provider }
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kosmo"));
        command
            .args(arguments)
            .current_dir(self.folder.path().join("project"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.folder.path())
            .env("ZAI_API_KEY", "test-key")
            .env("KOSMO_BASE_URL", &self.provider.url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, content: &str) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        fs::write(self.path(name), content).unwrap();
    }

    /// The last message of the next request.
    fn last_message(&self) -> String {
        let request = self.provider.request();
        request["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_owned()
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

fn interrupt(child: &Child) {
    assert!(Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap().success());
}

#[test]
fn does_a_task_with_tools() {
    let setup = Setup::new(vec![Reply::Call("file_read", json!({"path": "notes.txt"})), Reply::Say("It says hello.")]);
    fs::write(setup.folder.path().join("project/notes.txt"), "hello").unwrap();
    fs::write(setup.folder.path().join("project/AGENTS.md"), "Be kind.").unwrap();

    let output = setup.run(&["What do the notes say?"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "It says hello.\n");
    assert_eq!(stderr(&output), "");

    let first = setup.provider.request();
    assert_eq!(first["model"], "glm-5.2");
    assert!(first["messages"][0]["content"].as_str().unwrap().contains("Be kind."));
    assert_eq!(first["messages"][1]["content"], "What do the notes say?");
    let second = setup.provider.request();
    let (before, after) = (first["messages"].as_array().unwrap(), second["messages"].as_array().unwrap());
    assert_eq!(before[..], after[..before.len()], "the conversation only grows");
    assert_eq!(first["tools"], second["tools"]);
    assert_eq!(after.last().unwrap()["content"], "1\thello");
}

#[test]
fn commands_are_contained() {
    let run = |command: &str, arguments: &[&str]| {
        let setup = Setup::new(vec![Reply::Call("bash", json!({"command": command})), Reply::Say("Done.")]);
        let output = setup.run(&[&["Make it"], arguments].concat());
        assert!(output.status.success(), "{}", stderr(&output));
        setup.provider.request();
        let result = setup.last_message();
        (setup.path("project/made").exists(), setup.path("made").exists(), result, stdout(&output))
    };
    let (inside, outside, result, _) = run("echo hi > made; echo hi > ../made", &[]);
    assert!(inside && !outside, "{result}");
    let (inside, _, result, _) = run("echo hi > made", &["--read-only"]);
    assert!(!inside, "{result}");
    let (inside, _, result, _) = run("git push origin main; touch made", &[]);
    assert!(!inside && result.contains("Nobody is available"), "{result}");
    let (inside, _, result, _) = run("rm -rf ~; touch made", &["--yolo"]);
    assert!(!inside && result.contains("Not allowed"), "{result}");

    let (inside, outside, _, output) = run("echo hi > made; echo hi > ../made", &["--yolo", "-o", "json"]);
    assert!(inside && outside);
    let report: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(report["type"], "result");
    assert_eq!(report["text"], "Done.");
    assert_eq!(report["turns"], 2);
    assert_eq!(report["usage"], json!({"tokens_in": 200, "tokens_out": 20}));
    assert_eq!(report["tool_calls"][0]["name"], "bash");
}

#[test]
fn a_strange_project_has_to_be_trusted() {
    let push = json!({"command": "git push nowhere; touch made"});
    let setup = Setup::new(vec![
        Reply::Call("bash", push.clone()),
        Reply::Say("Done."),
        Reply::Call("bash", push),
        Reply::Say("Done."),
    ]);
    setup.write("project/.kosmo.yaml", "permissions: {allow: ['git push *', 'touch *']}");
    let output = setup.run(&["Push"]);
    assert!(stderr(&output).contains("Ignored permissions.allow"), "{}", stderr(&output));
    assert!(!setup.path("project/made").exists());

    assert!(stdout(&setup.run(&["trust", "--status"])).contains(": not trusted\n  permissions.allow"));
    assert!(stdout(&setup.run(&["trust"])).contains(": trusted"));
    let output = setup.run(&["Push"]);
    assert_eq!(stderr(&output), "");
    assert!(setup.path("project/made").exists());
    assert!(stdout(&setup.run(&["trust", "--revoke"])).contains("no longer trusted"));
    assert!(stdout(&setup.run(&["trust", "--status"])).contains("not trusted"));
}

#[test]
fn sessions_go_on() {
    let setup = Setup::new(vec![Reply::Say("One."), Reply::Say("Two."), Reply::Say("Three."), Reply::Say("Four.")]);
    let first: Value = serde_json::from_str(&stdout(&setup.run(&["First", "-o", "json"]))).unwrap();
    let id = first["session"].as_str().unwrap();
    assert!(stdout(&setup.run(&["sessions"])).contains("First"));
    let first = setup.provider.request();

    assert_eq!(stdout(&setup.run(&["Second", "-c"])), "Two.\n");
    let second = setup.provider.request();
    let contents = |request: &Value| -> Vec<String> {
        let messages = request["messages"].as_array().unwrap().iter().skip(1);
        messages.map(|message| message["content"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(contents(&second), ["First", "One.", "Second"]);
    assert_eq!(first["messages"][0], second["messages"][0], "the beginning stays the same");

    assert_eq!(stdout(&setup.run(&["Unsaved", "--no-session"])), "Three.\n");
    setup.provider.request();
    assert_eq!(stdout(&setup.run(&["Third", "--session", &id[..8]])), "Four.\n");
    assert_eq!(contents(&setup.provider.request()).len(), 5);

    let output = setup.run(&["Hi", "--session", "abc123"]);
    assert!(stderr(&output).contains("no session abc123"), "{}", stderr(&output));
}

#[test]
fn memories_reach_the_next_session() {
    let fact = json!({"title": "Builds", "content": "Run make twice", "kind": "project"});
    let setup = Setup::new(vec![Reply::Call("memory_save", fact), Reply::Say("Saved."), Reply::Say("Hi.")]);
    let output = setup.run(&["Remember this", "-o", "json"]);
    let report: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(report["errors"], json!([]));
    setup.provider.request();
    setup.provider.request();
    setup.run(&["Hello"]);
    let system = setup.provider.request()["messages"][0]["content"].clone();
    assert!(system.as_str().unwrap().contains("Builds: Run make twice"));
}

#[test]
fn limits_end_a_task() {
    let look = || Reply::Call("glob", json!({"pattern": "*"}));
    let setup = Setup::new(vec![look(), look(), look()]);
    let output = setup.run(&["Look", "--max-turns", "2", "-o", "json"]);
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!((&report["type"], &report["turns"]), (&json!("error"), &json!(2)));
    assert!(report["error"].as_str().unwrap().contains("2 answers"));

    let setup = Setup::new(vec![Reply::Hang]);
    let output = setup.run(&["Wait", "--timeout", "1"]);
    assert_eq!(stderr(&output), "Error: Stopped after 1 s, the time limit for this task.\n");
}

#[test]
fn commands_in_the_background_end_with_the_program() {
    let command = "echo $$ > pid; exec sleep 300";
    let setup = Setup::new(vec![
        Reply::Call("bash", json!({"command": command, "background": true})),
        Reply::Call("bash", json!({"command": "while [ ! -s pid ]; do sleep 0.05; done"})),
        Reply::Say("Started."),
    ]);
    assert_eq!(stdout(&setup.run(&["Start it", "--yolo"])), "Started.\n");
    let pid = fs::read_to_string(setup.path("project/pid")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let alive = Command::new("kill").args(["-0", pid.trim()]).stderr(Stdio::null()).status().unwrap().success();
    assert!(!alive, "{pid} still runs");
}

#[test]
fn streams_events_as_lines() {
    let setup = Setup::new(vec![Reply::Status(503, "busy"), Reply::Say("Hi.")]);
    let mut child = setup.command(&["-o", "stream-json"]).stdin(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"Say hi\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let events: Vec<Value> = stdout(&output).lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let types: Vec<&str> = events.iter().map(|event| event["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        [
            "turn_started",
            "segment_started",
            "appended",
            "retrying",
            "text_delta",
            "usage_changed",
            "appended",
            "turn_finished",
            "result"
        ]
    );
    assert_eq!(events[2]["message"]["text"], "Say hi");
    assert_eq!(events[8]["text"], "Hi.");
}

#[test]
fn an_input_that_stays_silent_is_ignored() {
    let setup = Setup::new(vec![Reply::Say("Hi.")]);
    let mut child = setup.command(&["Say hi"]).stdin(Stdio::piped()).spawn().unwrap();
    let _open = child.stdin.take();
    let output = child.wait_with_output().unwrap();
    assert_eq!(stdout(&output), "Hi.\n");
    assert!(stderr(&output).contains("Nothing came through the pipe"));
}

#[test]
fn problems_are_reported() {
    let setup = Setup::new(vec![Reply::Status(401, r#"{"error":{"message":"bad key"}}"#)]);
    let output = setup.run(&["Hi"]);
    assert_eq!((output.status.code(), stdout(&output).as_str()), (Some(1), ""));
    assert!(stderr(&output).contains("bad key"), "{}", stderr(&output));

    let output = setup.command(&["Hi", "-o", "json"]).env_remove("ZAI_API_KEY").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert!(report["error"].as_str().unwrap().contains("ZAI_API_KEY"));

    let output = setup.run(&[]);
    assert!(stderr(&output).contains("There is no task"));
}

#[test]
fn ctrl_c_ends_a_task() {
    let setup = Setup::new(vec![Reply::Hang]);
    let child = setup.command(&["Hi"]).spawn().unwrap();
    setup.provider.request();
    interrupt(&child);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(130));
    assert_eq!(stderr(&output), "Error: Interrupted.\n");
}

/// Plays all agents: the main one starts 25 that each write a file.
fn swarm(request: &Value) -> Reply {
    let messages = request["messages"].as_array().unwrap();
    let text = |message: &Value| message["content"].as_str().unwrap_or_default().to_owned();
    let task = text(&messages[1]);
    let is_result = |message: &&Value| message["role"] == "tool" && !text(message).starts_with("The session ended");
    let calls = messages.iter().filter(is_result).count();
    let Some(number) = task.strip_prefix("Write file ") else {
        if calls > 0 || messages.len() > 2 {
            return Reply::Say("All is written.");
        }
        let agents: Vec<Value> =
            (0..25).map(|n| json!({"id": format!("writer-{n}"), "task": format!("Write file {n}")})).collect();
        return Reply::Call("agent", json!({"agents": agents}));
    };
    match calls {
        0 => Reply::Call("file_write", json!({"path": format!("file{number}"), "content": number})),
        _ => {
            thread::sleep(Duration::from_millis(300));
            Reply::Call("report", json!({"success": true, "result": format!("Wrote {number}.")}))
        }
    }
}

#[test]
fn a_swarm_survives_being_killed() {
    let setup = Setup::with(Provider::answering(swarm));
    let mut child = setup.command(&["Write 25 files", "-o", "stream-json"]).spawn().unwrap();
    let mut done = 0;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        done += usize::from(line.unwrap().contains(r#""type":"reported""#));
        if done == 7 {
            child.kill().unwrap();
            break;
        }
    }
    child.wait().unwrap();
    let written = || (0..25).filter(|n| setup.path(&format!("project/file{n}")).exists()).count();
    assert!((7..25).contains(&written()), "{}", written());

    let output = setup.run(&["Go on", "-c", "-o", "json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stderr(&output).contains("Going on with unfinished agents"), "{}", stderr(&output));
    let report: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(report["text"], "All is written.");
    let agents = report["agents"].as_array().unwrap();
    assert!((8..=18).contains(&agents.len()), "{agents:?}");
    assert!(agents.iter().all(|agent| agent["status"] == "done"), "{agents:?} {}", stderr(&output));
    for n in 0..25 {
        assert_eq!(fs::read_to_string(setup.path(&format!("project/file{n}"))).unwrap(), n.to_string());
    }
    // The copies are gone, for git too.
    let sessions = fs::read_dir(setup.path(".kosmo/worktrees")).unwrap();
    assert_eq!(sessions.flat_map(|session| fs::read_dir(session.unwrap().path()).unwrap()).count(), 0);
    let git = |arguments: &[&str]| {
        let output = Command::new("git").arg("-C").arg(setup.path("project")).args(arguments).output().unwrap();
        stdout(&output)
    };
    assert_eq!(git(&["worktree", "list"]).lines().count(), 1);
    let status = git(&["status", "--short"]);
    assert_eq!(status.lines().count(), 25, "{status}");
}
