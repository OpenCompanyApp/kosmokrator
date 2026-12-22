use std::{
    env,
    io::{BufRead, Write, stdin, stdout},
    process, thread,
    time::Duration,
};

use kosmo_mcp::{Hub, State};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{Log, call, hub};

const KIND: &str = "KOSMO_TEST_SERVER";

/// Not a test, but the server of the others: they start this program again
/// with the name of this function.
#[test]
fn server() {
    let Ok(kind) = env::var(KIND) else { return };
    let send = |message: Value| writeln!(stdout(), "{message}").unwrap();
    let mut asked = false;
    for line in stdin().lock().lines() {
        let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let (id, method) = (message["id"].clone(), message["method"].as_str().unwrap_or_default().to_owned());
        let reply = |result: Value| send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
        let refuse = |code: i64| send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": "no"}}));
        let params = &message["params"];
        let modern = params["_meta"]["io.modelcontextprotocol/protocolVersion"] == "2026-07-28";
        match (&*kind, &*method) {
            ("fragile", "server/discover") => process::exit(1),
            ("silent", "server/discover") => {}
            ("modern", _) if !modern && !id.is_null() => refuse(-32600),
            ("modern", "server/discover") => {
                reply(
                    json!({"resultType": "complete", "supportedVersions": ["2026-07-28"], "instructions": "Be kind."}),
                );
            }
            (_, "initialize") => {
                eprintln!("starting up");
                reply(json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {}}));
            }
            (_, "notifications/initialized") => {
                send(json!({"jsonrpc": "2.0", "id": "s1", "method": "ping"}));
                send(json!({"jsonrpc": "2.0", "id": "s2", "method": "sampling/createMessage"}));
            }
            (_, "") => asked |= message["id"] == "s2" && message["error"]["code"] == -32601,
            (_, "tools/list") if params["cursor"].is_null() => reply(json!({
                "tools": [{"name": "echo", "description": "Says it again.", "inputSchema": {"type": "object"},
                           "annotations": {"readOnlyHint": true}}],
                "nextCursor": "2",
            })),
            (_, "tools/list") => reply(json!({"tools": [{"name": "crash"}, {"title": "without a name"}]})),
            (_, "tools/call") => match params["name"].as_str().unwrap() {
                "echo" => reply(json!({"content": [{"type": "text", "text": params["arguments"]["text"]}]})),
                "asked" => reply(json!({"content": [{"type": "text", "text": asked.to_string()}]})),
                "environment" => {
                    let names: Vec<String> = env::vars().map(|(name, _)| name).collect();
                    reply(json!({"content": [{"type": "text", "text": names.join(" ")}]}));
                }
                "slow" => {
                    for step in 1..=3 {
                        let token = &params["_meta"]["progressToken"];
                        send(json!({"method": "notifications/progress", "params": {
                            "progressToken": token, "progress": step, "total": 4, "message": "working"}}));
                        thread::sleep(Duration::from_millis(400));
                    }
                    reply(json!({"content": [{"type": "text", "text": "done"}]}));
                }
                "hang" => {}
                "rounds" if params["requestState"] == "again" => {
                    reply(json!({"resultType": "complete", "content": [{"type": "text", "text": "after two rounds"}]}));
                }
                "rounds" => reply(json!({"resultType": "input_required", "requestState": "again"})),
                "question" => reply(json!({"resultType": "input_required", "inputRequests": {"a": {}}})),
                "crash" => {
                    eprintln!("out of cheese");
                    process::exit(3);
                }
                _ => refuse(-32602),
            },
            (_, "notifications/cancelled") => {
                // Shows up in the next answer.
                asked = params["requestId"].is_u64();
            }
            _ => refuse(-32601),
        }
    }
    process::exit(0);
}

fn start(kind: &str, folder: &std::path::Path, more: &Value) -> std::sync::Arc<Hub> {
    let mut definition = json!({
        "command": env::current_exe().unwrap(),
        "args": ["stdio::server", "--exact", "--nocapture"],
        "env": {KIND: kind},
    });
    for (name, value) in more.as_object().into_iter().flatten() {
        definition[name] = value.clone();
    }
    hub(&definition, folder)
}

#[tokio::test]
async fn all_generations_work() {
    for kind in ["modern", "legacy", "silent", "fragile"] {
        let folder = tempfile::tempdir().unwrap();
        let hub = start(kind, folder.path(), &json!({}));
        assert_eq!(hub.status()[0].state, State::Idle);
        let (tools, instructions) = hub.tools("test").await.unwrap();
        let names: Vec<_> = tools.iter().map(|tool| (tool.name.as_str(), tool.read_only)).collect();
        assert_eq!(names, [("echo", true), ("crash", false)], "{kind}");
        assert_eq!(instructions.is_some(), kind == "modern");
        assert_eq!(hub.status()[0].state, State::Ready { tools: 2 });
        assert!(hub.is_read_only("test", "echo") && !hub.is_read_only("test", "crash"));
        assert_eq!(call(&hub, "echo", json!({"text": "hé"})).await.unwrap(), "hé", "{kind}");
        assert!(call(&hub, "unknown", json!({})).await.unwrap_err().contains("reported an error: no"));
    }
}

#[tokio::test]
async fn a_server_that_ended_starts_again() {
    let folder = tempfile::tempdir().unwrap();
    let hub = start("legacy", folder.path(), &json!({}));
    let error = call(&hub, "crash", json!({})).await.unwrap_err();
    assert!(error.contains("stopped") && error.contains("out of cheese"), "{error}");
    assert!(matches!(&hub.status()[0].state, State::Failed(_)));
    assert_eq!(call(&hub, "echo", json!({"text": "back"})).await.unwrap(), "back");
}

#[tokio::test]
async fn servers_see_only_what_they_need() {
    let folder = tempfile::tempdir().unwrap();
    let hub = start("legacy", folder.path(), &json!({}));
    let names = call(&hub, "environment", json!({})).await.unwrap();
    let names: Vec<&str> = names.split(' ').collect();
    assert!(names.contains(&"PATH") && names.contains(&KIND));
    // Set for all tests by Cargo.
    assert!(env::var_os("CARGO_MANIFEST_DIR").is_some() && !names.contains(&"CARGO_MANIFEST_DIR"));
    assert_eq!(call(&hub, "asked", json!({})).await.unwrap(), "true", "requests of the server get an answer");
}

#[tokio::test]
async fn progress_counts_as_a_sign_of_life() {
    let folder = tempfile::tempdir().unwrap();
    let hub = start("legacy", folder.path(), &json!({"timeout": 1}));
    let log = Log::default();
    let outcome = hub.call("test", "slow", &json!({}), &|text| log.add(text)).await.unwrap();
    assert_eq!(outcome.text, "done");
    assert_eq!(log.all(), ["25% · working", "50% · working", "75% · working"]);
    let error = call(&hub, "hang", json!({})).await.unwrap_err();
    assert_eq!(error, "gave no answer within 1 seconds");
}

#[tokio::test]
async fn dropped_calls_are_cancelled() {
    let folder = tempfile::tempdir().unwrap();
    let hub = start("silent", folder.path(), &json!({}));
    hub.tools("test").await.unwrap();
    let nothing = json!({});
    let hang = hub.call("test", "hang", &nothing, &|_| {});
    assert!(timeout(Duration::from_millis(100), hang).await.is_err());
    assert_eq!(call(&hub, "asked", json!({})).await.unwrap(), "true");
}

#[tokio::test]
async fn calls_can_take_several_rounds() {
    let folder = tempfile::tempdir().unwrap();
    let hub = start("modern", folder.path(), &json!({}));
    assert_eq!(call(&hub, "rounds", json!({})).await.unwrap(), "after two rounds");
    assert!(call(&hub, "question", json!({})).await.unwrap_err().contains("ask the user"));
}

#[tokio::test]
async fn problems_at_the_start_are_explained() {
    let folder = tempfile::tempdir().unwrap();
    let missing = hub(&json!({"command": "no-such-program"}), folder.path());
    assert!(call(&missing, "x", json!({})).await.unwrap_err().contains("there is no program"));
    let unset = hub(&json!({"command": "x", "args": ["${KOSMO_NOT_SET}"]}), folder.path());
    assert!(call(&unset, "x", json!({})).await.unwrap_err().contains("${KOSMO_NOT_SET}"));
    let broken = hub(&json!({"command": "sh", "args": ["-c", "echo bad luck >&2; exit 1"]}), folder.path());
    assert!(call(&broken, "x", json!({})).await.unwrap_err().contains("bad luck"));
    let unknown = broken.call("other", "x", &json!({}), &|_| {}).await.unwrap_err();
    assert!(unknown.to_string().contains("there are: test"));
}
