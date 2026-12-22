//! A scripted provider, and a folder to work in.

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
pub struct Provider {
    pub url: String,
    pub requests: Receiver<Value>,
}

pub enum Reply {
    Say(&'static str),
    Call(&'static str, Value),
    Status(u16, &'static str),
    Hang,
}

impl Provider {
    pub fn start(replies: Vec<Reply>) -> Self {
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
    pub fn answering(reply: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Self {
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

    pub fn request(&self) -> Value {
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
    serde_json::from_str(&read_text(stream).1).unwrap()
}

/// The head and the body of a request.
fn read_text(stream: &TcpStream) -> (String, String) {
    let mut reader = BufReader::new(stream);
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let start = head.len();
        reader.read_line(&mut head).unwrap();
        let line = head[start..].trim();
        if line.is_empty() {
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
    (head, String::from_utf8(body).unwrap())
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

pub struct Setup {
    pub folder: TempDir,
    pub provider: Provider,
    /// More for the environment.
    pub variables: Vec<(&'static str, String)>,
}

/// What a website was asked.
pub struct Asked {
    /// Method and path, such as `POST /token`.
    pub what: String,
    /// The head of the request in lower case.
    pub head: String,
    pub body: String,
}

/// Starts a website and returns its address. A page is a status, a content type and a text.
pub fn website(page: impl Fn(&Asked) -> (u16, &'static str, String) + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let page = std::sync::Arc::new(page);
    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let page = page.clone();
            thread::spawn(move || {
                let (head, body) = read_text(&stream);
                let what = head.split(" HTTP/").next().unwrap().to_owned();
                let (status, kind, text) = page(&Asked { what, head: head.to_lowercase(), body });
                let length = text.len();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {length}\r\n\
                     connection: close\r\n\r\n{text}"
                )
                .unwrap();
            });
        }
    });
    url
}

/// Opens a page as a browser does, and returns it.
pub fn visit(url: &str) -> String {
    let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    write!(stream, "GET /{path} HTTP/1.1\r\nhost: {host}\r\n\r\n").unwrap();
    let mut page = String::new();
    stream.read_to_string(&mut page).unwrap();
    page
}

impl Setup {
    pub fn new(replies: Vec<Reply>) -> Self {
        Self::with(Provider::start(replies))
    }

    pub fn with(provider: Provider) -> Self {
        // Not in the temporary folder, which commands may change.
        let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        fs::create_dir(folder.path().join("project")).unwrap();
        let project = folder.path().join("project");
        assert!(Command::new("git").args(["init", "-q"]).arg(project).status().unwrap().success());
        Self { folder, provider, variables: Vec::new() }
    }

    pub fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kosmo"));
        command
            .args(arguments)
            .current_dir(self.folder.path().join("project"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.folder.path())
            .env("ZAI_API_KEY", "test-key")
            .env("KOSMO_BASE_URL", &self.provider.url)
            .envs(self.variables.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    pub fn write(&self, name: &str, content: &str) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        fs::write(self.path(name), content).unwrap();
    }

    /// The last message of the next request.
    pub fn last_message(&self) -> String {
        let request = self.provider.request();
        request["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_owned()
    }

    pub fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

pub fn interrupt(child: &Child) {
    assert!(Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap().success());
}
