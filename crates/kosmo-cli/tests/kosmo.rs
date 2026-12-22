//! Runs the real binary against a scripted provider.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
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
                let (mut stream, _) = listener.accept().unwrap();
                sender.send(read_request(&stream)).unwrap();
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
                    Reply::Hang => open.push(stream),
                }
            }
            thread::sleep(Duration::from_secs(60));
        });
        Self { url, requests }
    }

    fn request(&self) -> Value {
        self.requests.recv_timeout(Duration::from_secs(20)).expect("a request")
    }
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
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("project")).unwrap();
        Self { folder, provider: Provider::start(replies) }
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
fn commands_need_permission() {
    let run = |arguments: &[&str]| {
        let setup = Setup::new(vec![Reply::Call("bash", json!({"command": "echo hi > made"})), Reply::Say("Done.")]);
        let output = setup.run(arguments);
        assert!(output.status.success(), "{}", stderr(&output));
        setup.provider.request();
        let messages = setup.provider.request()["messages"].clone();
        let result = messages.as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_owned();
        (setup.folder.path().join("project/made").exists(), result, stdout(&output))
    };
    let (made, result, _) = run(&["Make it"]);
    assert!(!made && result.contains("Not allowed"), "{result}");
    let (made, result, _) = run(&["Make it", "--read-only"]);
    assert!(!made && result.contains("read-only"), "{result}");

    let (made, _, output) = run(&["Make it", "--yolo", "-o", "json"]);
    assert!(made);
    let report: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(report["type"], "result");
    assert_eq!(report["text"], "Done.");
    assert_eq!(report["turns"], 2);
    assert_eq!(report["usage"], json!({"tokens_in": 200, "tokens_out": 20}));
    assert_eq!(report["tool_calls"][0]["name"], "bash");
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
        ["turn_started", "appended", "retrying", "text_delta", "usage_changed", "appended", "turn_finished", "result"]
    );
    assert_eq!(events[1]["message"]["text"], "Say hi");
    assert_eq!(events[7]["text"], "Hi.");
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
