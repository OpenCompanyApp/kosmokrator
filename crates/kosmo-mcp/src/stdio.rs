//! Servers that run as a process on this machine.

use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    process::Stdio as Pipe,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::timeout,
};

use crate::{McpError, Progress, answer, progress_text, tidy, unwrap};

/// What a server gets to see of the user's environment. Keys and tokens are not
/// among it; a server that needs one names it in its definition.
const INHERITED: [&str; 24] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "TMPDIR",
    "TEMP",
    "TMP",
    "TZ",
    "LANG",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "DISPLAY",
    "WAYLAND_DISPLAY",
];
const GRACE: Duration = Duration::from_secs(2);
const MAX_LINE: u64 = 64 * 1024 * 1024;

enum Incoming {
    Progress(String),
    Answer(Value),
}

pub(crate) struct Stdio {
    /// Closing it closes the input of the process, which asks it to stop.
    outgoing: UnboundedSender<Value>,
    shared: Arc<Shared>,
    next: AtomicU64,
    group: Option<Pid>,
}

#[derive(Default)]
struct Shared {
    /// `None` when the process has ended.
    waiting: Mutex<Option<HashMap<u64, UnboundedSender<Incoming>>>>,
    /// The last lines it wrote for people.
    errors: Mutex<VecDeque<String>>,
}

impl Shared {
    fn waiting(&self) -> MutexGuard<'_, Option<HashMap<u64, UnboundedSender<Incoming>>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn last_words(&self) -> String {
        let errors = self.errors.lock().unwrap_or_else(PoisonError::into_inner);
        tidy(&errors.iter().map(String::as_str).collect::<Vec<_>>().join(" "), 600)
    }
}

impl Stdio {
    pub fn start(
        command: &str,
        arguments: &[String],
        environment: &[(String, String)],
        directory: &Path,
    ) -> Result<Self, McpError> {
        let inherited = std::env::vars_os().filter(|(name, _)| {
            name.to_str()
                .is_some_and(|name| INHERITED.contains(&name) || name.starts_with("LC_") || name.starts_with("XDG_"))
        });
        let mut process = Command::new(command);
        process
            .args(arguments)
            .env_clear()
            .envs(inherited)
            .envs(environment.iter().map(|(name, value)| (name, value)))
            .current_dir(directory)
            .stdin(Pipe::piped())
            .stdout(Pipe::piped())
            .stderr(Pipe::piped());
        // SAFETY: `setsid` is a plain system call, which is allowed between fork and exec.
        #[allow(unsafe_code)]
        unsafe {
            // Ctrl+C in the terminal is not meant for the server, and everything
            // it starts can be stopped together.
            process.pre_exec(|| Ok(rustix::process::setsid().map(drop)?));
        }
        let mut child = process.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => McpError::Start(format!("there is no program {command:?}")),
            _ => McpError::Start(error.to_string()),
        })?;
        let group = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
        let shared = Arc::new(Shared { waiting: Mutex::new(Some(HashMap::new())), ..Shared::default() });
        let (outgoing, queue) = unbounded_channel();
        let (input, output, errors) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let missing = || McpError::Start("it has no input or output".to_owned());
        tokio::spawn(write(input.ok_or_else(missing)?, queue));
        let errors = tokio::spawn(listen(errors.ok_or_else(missing)?, shared.clone()));
        // Weak, so that the input closes when nobody uses the server any more.
        let replies = outgoing.downgrade();
        let output = output.ok_or_else(missing)?;
        let known = shared.clone();
        tokio::spawn(async move {
            read(child, output, &known, |reply| {
                if let Some(outgoing) = replies.upgrade() {
                    let _ = outgoing.send(reply);
                }
            })
            .await;
            // What it said last explains why it ended.
            let _ = timeout(Duration::from_millis(500), errors).await;
            known.waiting().take();
        });
        Ok(Self { outgoing, shared, next: AtomicU64::new(1), group })
    }

    pub fn is_closed(&self) -> bool {
        self.shared.waiting().is_none()
    }

    pub fn notify(&self, method: &str) {
        let _ = self.outgoing.send(json!({"jsonrpc": "2.0", "method": method}));
    }

    /// Sends a request and waits for the answer. `limit` counts from the last
    /// sign of life. Dropping the future cancels the request.
    pub async fn request(
        &self,
        method: &str,
        mut params: Value,
        limit: Duration,
        progress: Progress<'_>,
    ) -> Result<Value, McpError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        params["_meta"]["progressToken"] = json!(id);
        let (sender, mut incoming) = unbounded_channel();
        match &mut *self.shared.waiting() {
            Some(waiting) => waiting.insert(id, sender),
            None => return Err(McpError::Closed(self.shared.last_words())),
        };
        let mut call = Call { server: self, id, cancel: method != "initialize" };
        let _ = self.outgoing.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            match timeout(limit, incoming.recv()).await {
                Ok(Some(Incoming::Progress(text))) => progress(text),
                Ok(Some(Incoming::Answer(response))) => {
                    call.cancel = false;
                    return unwrap(response);
                }
                Ok(None) => {
                    call.cancel = false;
                    return Err(McpError::Closed(self.shared.last_words()));
                }
                Err(_) => return Err(McpError::Timeout(limit)),
            }
        }
    }
}

/// Tidies up after a request, also when nobody waits for it any more.
struct Call<'a> {
    server: &'a Stdio,
    id: u64,
    cancel: bool,
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        if let Some(waiting) = &mut *self.server.shared.waiting() {
            waiting.remove(&self.id);
        }
        if self.cancel {
            let params = json!({"requestId": self.id, "reason": "The user or the agent stopped waiting."});
            let message = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": params});
            let _ = self.server.outgoing.send(message);
        }
    }
}

impl Drop for Stdio {
    fn drop(&mut self) {
        let Some(group) = self.group.filter(|_| !self.is_closed()) else { return };
        let _ = kill_process_group(group, Signal::TERM);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                tokio::time::sleep(GRACE).await;
                let _ = kill_process_group(group, Signal::KILL);
            });
        }
    }
}

async fn write(mut input: ChildStdin, mut queue: UnboundedReceiver<Value>) {
    while let Some(message) = queue.recv().await {
        let mut line = message.to_string();
        line.push('\n');
        if input.write_all(line.as_bytes()).await.is_err() || input.flush().await.is_err() {
            break;
        }
    }
}

async fn read(mut child: Child, output: ChildStdout, shared: &Shared, reply: impl Fn(Value)) {
    let mut output = BufReader::new(output);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut output).take(MAX_LINE).read_until(b'\n', &mut line).await {
            Ok(count) if count > 0 => {}
            _ => break,
        }
        // Some servers print other things here as well, which are none of our business.
        let Ok(message) = serde_json::from_slice::<Value>(&line) else { continue };
        let send = |id: Option<u64>, incoming| {
            if let (Some(id), Some(waiting)) = (id, &*shared.waiting())
                && let Some(sender) = waiting.get(&id)
            {
                let _ = sender.send(incoming);
            }
        };
        match message["method"].as_str() {
            Some(method) if message.get("id").is_some() => reply(answer(&message["id"], method)),
            Some(_) => {
                if let Some(text) = progress_text(&message) {
                    send(message["params"]["progressToken"].as_u64(), Incoming::Progress(text));
                }
            }
            None => send(message["id"].as_u64(), Incoming::Answer(message)),
        }
    }
    // Without output it is of no use, also when it still runs.
    if timeout(GRACE, child.wait()).await.is_err() {
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
}

async fn listen(errors: ChildStderr, shared: Arc<Shared>) {
    let mut lines = BufReader::new(errors);
    let mut line = Vec::new();
    while let Ok(1..) = (&mut lines).take(64 * 1024).read_until(b'\n', &mut line).await {
        let text = String::from_utf8_lossy(&line).trim().to_owned();
        line.clear();
        if text.is_empty() {
            continue;
        }
        let mut errors = shared.errors.lock().unwrap_or_else(PoisonError::into_inner);
        errors.push_back(text);
        if errors.len() > 8 {
            errors.pop_front();
        }
    }
}
