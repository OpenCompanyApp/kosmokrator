//! JSON-RPC with the client, one message per line.

use std::{
    collections::HashMap,
    io::Write,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

use serde_json::{Value, json};
use tokio::sync::oneshot;

/// Why a request can't be answered.
#[derive(Debug)]
pub struct Problem {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl Problem {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }

    pub fn not_json() -> Self {
        Self::new(-32700, "This is not JSON.")
    }

    pub fn request(message: impl Into<String>) -> Self {
        Self::new(-32600, message)
    }

    pub fn method(name: &str) -> Self {
        Self::new(-32601, format!("There is no method {name:?}."))
    }

    pub fn params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(-32603, message)
    }

    pub fn login(message: impl Into<String>) -> Self {
        Self::new(-32000, message)
    }

    pub fn no_session(id: &str) -> Self {
        Self { data: Some(json!({"sessionId": id})), ..Self::new(-32002, "There is no such session.") }
    }

    /// Whether the problem is that there is no such session.
    pub fn is_missing(&self) -> bool {
        self.code == -32002
    }

    pub fn cancelled() -> Self {
        Self::new(-32800, "The request was cancelled.")
    }
}

/// The other side. All clones write to the same output.
#[derive(Clone)]
pub struct Peer(Arc<Inner>);

struct Inner {
    output: mpsc::Sender<Value>,
    next: AtomicU64,
    /// Requests that the client has not answered yet.
    waiting: Mutex<HashMap<u64, oneshot::Sender<Option<Value>>>>,
}

impl Peer {
    /// Writes on a thread of its own, so that a slow client holds up nobody.
    pub fn new(mut output: impl Write + Send + 'static) -> Self {
        let (sender, messages) = mpsc::channel::<Value>();
        thread::spawn(move || {
            for message in messages {
                if writeln!(output, "{message}").and_then(|()| output.flush()).is_err() {
                    break;
                }
            }
        });
        Self(Arc::new(Inner { output: sender, next: AtomicU64::new(1), waiting: Mutex::default() }))
    }

    fn write(&self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        // When nobody reads any more, the input ends as well.
        let _ = self.0.output.send(message);
    }

    fn waiting(&self) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<Option<Value>>>> {
        self.0.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn answer(&self, id: &Value, result: Result<Value, Problem>) {
        self.write(match result {
            Ok(result) => json!({"id": id, "result": result}),
            Err(Problem { code, message, data: None }) => {
                json!({"id": id, "error": {"code": code, "message": message}})
            }
            Err(Problem { code, message, data }) => {
                json!({"id": id, "error": {"code": code, "message": message, "data": data}})
            }
        });
    }

    /// Tells the client what happened in a session.
    pub fn update(&self, session: &str, update: Value) {
        self.write(json!({"method": "session/update", "params": {"sessionId": session, "update": update}}));
    }

    /// Asks the client something. The answer is `None` when it is an error.
    pub fn ask(&self, method: &str, params: Value) -> (u64, oneshot::Receiver<Option<Value>>) {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        let (sender, answer) = oneshot::channel();
        self.waiting().insert(id, sender);
        self.write(json!({"id": id, "method": method, "params": params}));
        (id, answer)
    }

    /// Takes a request back.
    pub fn withdraw(&self, id: u64) {
        if self.waiting().remove(&id).is_some() {
            self.write(json!({"method": "$/cancel_request", "params": {"requestId": id}}));
        }
    }

    /// The client answered one of the requests.
    pub fn answered(&self, mut message: Value) {
        let sender = message["id"].as_u64().and_then(|id| self.waiting().remove(&id));
        if let Some(sender) = sender {
            let _ = sender.send(message.as_object_mut().and_then(|message| message.remove("result")));
        }
    }
}
