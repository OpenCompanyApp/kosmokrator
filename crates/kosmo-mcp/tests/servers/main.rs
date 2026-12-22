//! The client against servers of all kinds, played by this same program.

mod remote;
mod stdio;

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use kosmo_login::Vault;
use kosmo_mcp::{Definition, Hub};
use kosmo_net::HttpClient;
use serde_json::Value;

/// A session with one server called `test`.
fn hub(definition: &Value, folder: &Path) -> Arc<Hub> {
    let definition = Definition::read("test", definition);
    let http = HttpClient::new().unwrap();
    Arc::new(Hub::new(vec![definition], folder.to_owned(), http, Vault::new(folder)))
}

async fn call(hub: &Hub, tool: &str, arguments: Value) -> Result<String, String> {
    let outcome = hub.call("test", tool, &arguments, &|_| {}).await;
    outcome.map(|outcome| outcome.text).map_err(|error| error.to_string())
}

#[derive(Default, Clone)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn add(&self, text: impl Into<String>) {
        self.0.lock().unwrap().push(text.into());
    }

    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}
