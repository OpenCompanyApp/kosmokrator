//! `kosmo acp`, used by a client that checks every message against the protocol.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin},
    sync::mpsc::{Receiver, channel},
    thread,
    time::Duration,
};

use agent_client_protocol_schema::v1 as acp;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{connect::GREETER, support::*};

struct Client {
    process: Child,
    input: Option<ChildStdin>,
    output: Receiver<Value>,
    next: u64,
    /// Updates with their session, since they were last taken.
    updates: Vec<(String, Value)>,
}

/// Fails when the protocol doesn't know something in the message.
fn check<T: DeserializeOwned + Serialize>(message: &Value) {
    let read: T = serde_json::from_value(message.clone()).unwrap_or_else(|error| panic!("{error}: {message}"));
    let known = serde_json::to_value(read).unwrap();
    compare(message, &known, message);
}

fn compare(sent: &Value, known: &Value, message: &Value) {
    match (sent, known) {
        (Value::Object(sent), Value::Object(known)) => {
            for (name, value) in sent {
                let empty = value.is_null() || value.as_array().is_some_and(Vec::is_empty) || *value == json!(false);
                match known.get(name) {
                    Some(known) => compare(value, known, message),
                    None => assert!(empty || value == "pending" || value == "other", "{name} is unknown in {message}"),
                }
            }
        }
        (Value::Array(sent), Value::Array(known)) => {
            assert_eq!(sent.len(), known.len(), "{message}");
            sent.iter().zip(known).for_each(|(sent, known)| compare(sent, known, message));
        }
        _ => {
            assert_eq!(sent.as_f64().map_or(sent.clone(), Into::into), known.as_f64().map_or(known.clone(), Into::into))
        }
    }
}

impl Client {
    /// Starts the agent and tells it what this client can do.
    fn start(setup: &Setup, capabilities: &Value) -> Self {
        let mut client = Self::silent(setup, &[]);
        let answer = client.ask("initialize", json!({"protocolVersion": 1, "clientCapabilities": capabilities}));
        assert_eq!(answer["protocolVersion"], 1);
        assert_eq!(answer["agentInfo"]["name"], "kosmokrator");
        client
    }

    fn silent(setup: &Setup, arguments: &[&str]) -> Self {
        let mut command = setup.command(&[&["acp"], arguments].concat());
        let mut process = command.stdin(std::process::Stdio::piped()).spawn().unwrap();
        let lines = BufReader::new(process.stdout.take().unwrap()).lines();
        let (sender, output) = channel();
        thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                let _ = sender.send(serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON: {line}")));
            }
        });
        Self { input: process.stdin.take(), process, output, next: 0, updates: Vec::new() }
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}));
        self.next
    }

    /// The next request or answer of the agent. Updates are kept.
    fn receive(&mut self) -> Value {
        loop {
            let message = self.output.recv_timeout(Duration::from_secs(20)).expect("a message of the agent");
            assert_eq!(message["jsonrpc"], "2.0");
            if message["method"] != "session/update" {
                return message;
            }
            check::<acp::SessionNotification>(&message["params"]);
            let session = message["params"]["sessionId"].as_str().unwrap().to_owned();
            self.updates.push((session, message["params"]["update"].clone()));
        }
    }

    fn answer(&mut self, id: u64) -> Value {
        let message = self.receive();
        assert_eq!(message["id"], id, "{message}");
        message
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let id = self.request(method, params);
        let message = self.answer(id);
        let result = message.get("result").unwrap_or_else(|| panic!("{method}: {message}")).clone();
        match method {
            "initialize" => check::<acp::InitializeResponse>(&result),
            "session/new" => check::<acp::NewSessionResponse>(&result),
            "session/load" => check::<acp::LoadSessionResponse>(&result),
            "session/resume" => check::<acp::ResumeSessionResponse>(&result),
            "session/list" => check::<acp::ListSessionsResponse>(&result),
            "session/set_config_option" => check::<acp::SetSessionConfigOptionResponse>(&result),
            "session/prompt" => check::<acp::PromptResponse>(&result),
            _ => assert_eq!(result, json!({})),
        }
        result
    }

    fn fails(&mut self, method: &str, params: Value) -> i64 {
        let id = self.request(method, params);
        let message = self.answer(id);
        message["error"]["code"].as_i64().unwrap_or_else(|| panic!("{method}: {message}"))
    }

    fn open(&mut self, setup: &Setup) -> String {
        let answer = self.ask("session/new", json!({"cwd": setup.path("project"), "mcpServers": []}));
        answer["sessionId"].as_str().unwrap().to_owned()
    }

    fn prompt(&mut self, session: &str, text: &str) -> u64 {
        self.request("session/prompt", prompt(session, text))
    }

    /// Prompts and returns why it ended.
    fn say(&mut self, session: &str, text: &str) -> String {
        self.ask("session/prompt", prompt(session, text))["stopReason"].as_str().unwrap().to_owned()
    }

    /// The updates of one kind since the last call, and forgets the others.
    fn updates(&mut self, kind: &str) -> Vec<Value> {
        let updates = std::mem::take(&mut self.updates).into_iter().map(|(_, update)| update);
        updates.filter(|update| update["sessionUpdate"] == kind).collect()
    }

    fn end(mut self) {
        drop(self.input.take());
        assert!(self.process.wait().unwrap().success());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn prompt(session: &str, text: &str) -> Value {
    json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]})
}

fn texts(updates: &[Value]) -> String {
    updates.iter().filter_map(|update| update["content"]["text"].as_str()).collect()
}

#[test]
fn editors_see_the_work_and_find_it_again() {
    let setup = Setup::new(vec![
        Reply::Call("file_write", json!({"path": "a.txt", "content": "one\ntwo\n"})),
        Reply::Call("file_edit", json!({"path": "a.txt", "old_string": "two", "new_string": "2"})),
        Reply::Call("tasks", json!({"tasks": [{"title": "Count", "status": "in_progress"}]})),
        Reply::Say("Done."),
        Reply::Say("Again."),
    ]);
    let mut client = Client::start(&setup, &json!({}));
    let session = client.open(&setup);
    assert_eq!(client.say(&session, "Write a file"), "end_turn");
    let updates = client.updates.clone();
    let of = |kind: &str| -> Vec<Value> {
        updates.iter().map(|(_, update)| update.clone()).filter(|update| update["sessionUpdate"] == kind).collect()
    };
    assert_eq!(texts(&of("agent_message_chunk")), "Done.");
    assert_eq!(of("session_info_update")[0]["title"], "Write a file");
    assert_eq!(of("plan")[0]["entries"][0], json!({"content": "Count", "priority": "medium", "status": "in_progress"}));
    assert!(of("available_commands_update")[0]["availableCommands"].to_string().contains("\"review\""));
    let calls = of("tool_call");
    let file = setup.path("project/a.txt");
    assert_eq!((&calls[1]["title"], &calls[1]["kind"]), (&json!("Edit a.txt"), &json!("edit")));
    assert_eq!(calls[1]["locations"][0]["path"], json!(file));
    assert_ne!(calls[0]["toolCallId"], calls[1]["toolCallId"], "the provider gives all calls the same id");
    let changed = of("tool_call_update").into_iter().filter(|update| update["toolCallId"] == calls[1]["toolCallId"]);
    let changed: Vec<Value> = changed.collect();
    assert_eq!(changed.iter().map(|update| &update["status"]).collect::<Vec<_>>(), ["in_progress", "completed"]);
    let diff = json!({"type": "diff", "path": file, "newText": "one\n2\n", "oldText": "one\ntwo\n"});
    assert_eq!(changed[1]["content"], json!([diff]));
    assert!(of("usage_update").last().unwrap()["used"].as_u64().unwrap() > 0);

    client.updates.clear();
    assert_eq!(client.ask("session/close", json!({"sessionId": session})), json!({}));
    assert_eq!(client.fails("session/prompt", prompt(&session, "Hello?")), -32002);
    let sessions = client.ask("session/list", json!({"cwd": setup.path("project")}));
    assert_eq!(
        (&sessions["sessions"][0]["sessionId"], &sessions["sessions"][0]["title"]),
        (&json!(session), &json!("Write a file"))
    );
    assert_eq!(client.ask("session/list", json!({"cwd": "/nowhere"}))["sessions"], json!([]));

    let known = json!({"sessionId": session, "cwd": setup.path("project"), "mcpServers": []});
    client.ask("session/load", known.clone());
    let replayed: Vec<Value> = client.updates.iter().map(|(_, update)| update["sessionUpdate"].clone()).collect();
    assert_eq!(replayed[0], "user_message_chunk");
    assert_eq!(texts(&client.updates("agent_message_chunk")), "Done.");
    // One that is open can be opened again.
    client.ask("session/resume", known);
    assert!(client.updates("user_message_chunk").is_empty());
    assert_eq!(client.say(&session, "Once more"), "end_turn");
    assert_eq!(texts(&client.updates("agent_message_chunk")), "Again.");

    for _ in 0..2 {
        assert_eq!(client.ask("session/delete", json!({"sessionId": session})), json!({}));
    }
    assert_eq!(client.ask("session/list", json!({}))["sessions"], json!([]));
    client.end();
}

#[test]
fn editors_allow_what_leaves_the_project() {
    let write = |path: &str| Reply::Call("file_write", json!({"path": path, "content": "x"}));
    let setup = Setup::new(vec![
        write("../a"),
        Reply::Say("Ok."),
        write("../b"),
        Reply::Say("No."),
        write("../c"),
        Reply::Say("-"),
    ]);
    let mut client = Client::start(&setup, &json!({}));
    let session = client.open(&setup);
    let mut turn = |outcome: Value| {
        let id = client.prompt(&session, "Write it");
        let asked = client.receive();
        assert_eq!(asked["method"], "session/request_permission");
        check::<acp::RequestPermissionRequest>(&asked["params"]);
        assert!(asked["params"]["toolCall"]["title"].as_str().unwrap().starts_with("Write "), "{asked}");
        if outcome["outcome"] == "cancelled" {
            client.notify("session/cancel", json!({"sessionId": session}));
        }
        client.send(&json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"outcome": outcome}}));
        loop {
            // The agent may take its request back in the meantime.
            let message = client.receive();
            if message["method"] != "$/cancel_request" {
                assert_eq!(message["id"], id);
                return message["result"]["stopReason"].clone();
            }
        }
    };
    assert_eq!(turn(json!({"outcome": "selected", "optionId": "once"})), "end_turn");
    assert_eq!(turn(json!({"outcome": "selected", "optionId": "no"})), "end_turn");
    assert_eq!(turn(json!({"outcome": "cancelled"})), "cancelled");
    assert_eq!(["a", "b", "c"].map(|name| setup.path(name).exists()), [true, false, false]);
}

#[test]
fn questions_need_a_client_with_forms() {
    let question = json!({"question": "Which?", "options": [{"label": "Sun"}, {"label": "Moon"}]});
    let setup = Setup::new(vec![Reply::Call("ask_user", question), Reply::Say("Moon it is."), Reply::Say("Hi.")]);
    let mut client = Client::start(&setup, &json!({"elicitation": {"form": {}}}));
    let session = client.open(&setup);
    let id = client.prompt(&session, "Ask me");
    let asked = client.receive();
    assert_eq!(asked["method"], "elicitation/create");
    check::<acp::CreateElicitationRequest>(&asked["params"]);
    let answer = json!({"action": "accept", "content": {"answer": "Moon"}});
    client.send(&json!({"jsonrpc": "2.0", "id": asked["id"], "result": answer}));
    assert_eq!(client.answer(id)["result"]["stopReason"], "end_turn");
    assert!(setup.provider.request()["tools"].to_string().contains("ask_user"));
    assert!(setup.last_message().contains("Moon"));

    let mut client = Client::start(&setup, &json!({"elicitation": {}}));
    let session = client.open(&setup);
    client.say(&session, "Hello");
    assert!(!setup.provider.request()["tools"].to_string().contains("ask_user"));
}

fn swarm() -> Setup {
    Setup::with(Provider::answering(|request| {
        let messages = request["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if messages
            .iter()
            .any(|message| message["content"].as_str().is_some_and(|text| text.contains("Count the stars")))
        {
            return Reply::Say("Seven.");
        }
        match last["role"].as_str() {
            Some("tool") => Reply::Say("Seven stars."),
            _ => {
                Reply::Call("agent", json!({"agents": [{"id": "mira", "role": "explore", "task": "Count the stars"}]}))
            }
        }
    }))
}

#[test]
fn clients_can_follow_other_agents() {
    let setup = swarm();
    let mut client = Client::start(&setup, &json!({"subagents": {}, "session": {"notices": {}, "compaction": {}}}));
    let session = client.open(&setup);
    assert_eq!(client.say(&session, "How many stars?"), "end_turn");
    let child = format!("{session}/mira");
    let said: Vec<(String, Value)> = std::mem::take(&mut client.updates);
    let first = said.iter().position(|(_, update)| update["sessionId"] == child.as_str()).unwrap();
    assert_eq!(said[first].0, session);
    assert_eq!(said[first].1["title"], "mira");
    let own: Vec<&Value> = said.iter().filter(|(id, _)| *id == child).map(|(_, update)| update).collect();
    assert!(said.iter().position(|(id, _)| *id == child).unwrap() > first, "it is announced first");
    assert!(own.iter().any(|update| update["sessionUpdate"] == "session_message"));
    assert!(own.iter().any(|update| update["content"]["text"] == "Seven."));
    let states: Vec<&Value> =
        said.iter().map(|(_, update)| &update["state"]).filter(|state| !state.is_null()).collect();
    assert_eq!(states.last().unwrap(), &&json!({"state": "idle", "stopReason": "end_turn"}));
    assert_eq!(client.fails("session/prompt", prompt(&child, "And you?")), -32602);

    // The session with all its agents is let go, so that it can be loaded again.
    client.ask("session/load", json!({"sessionId": session, "cwd": setup.path("project"), "mcpServers": []}));
    assert_eq!(texts(&client.updates("agent_message_chunk")), "Seven stars.");
    client.end();
}

#[test]
fn simple_clients_only_see_the_main_agent() {
    let setup = swarm();
    let mut client = Client::start(&setup, &json!({}));
    let session = client.open(&setup);
    assert_eq!(client.say(&session, "How many stars?"), "end_turn");
    assert!(client.updates.iter().all(|(id, _)| *id == session));
    assert_eq!(texts(&client.updates("agent_message_chunk")), "Seven stars.");
}

#[test]
fn turns_can_be_cancelled_and_can_fail() {
    let failure = Reply::Status(400, r#"{"error": {"message": "No such model"}}"#);
    let setup = Setup::new(vec![Reply::Hang, Reply::Hang, failure, Reply::Say("Fine.")]);
    let mut client = Client::start(&setup, &json!({}));
    let session = client.open(&setup);
    let id = client.prompt(&session, "Wait");
    setup.provider.request();
    client.notify("session/cancel", json!({"sessionId": session}));
    assert_eq!(client.answer(id)["result"]["stopReason"], "cancelled");
    let id = client.prompt(&session, "Wait again");
    setup.provider.request();
    client.notify("$/cancel_request", json!({"requestId": id}));
    assert_eq!(client.answer(id)["result"]["stopReason"], "cancelled");

    let id = client.prompt(&session, "Fail");
    let error = client.answer(id)["error"].clone();
    assert_eq!(error["code"], -32603);
    assert!(error["message"].as_str().unwrap().contains("No such model"), "{error}");
    assert_eq!(client.say(&session, "Better now?"), "end_turn");
}

#[test]
fn sessions_have_options_commands_and_servers() {
    let greet = Reply::Call("mcp_call", json!({"server": "greeter", "tool": "greet", "arguments": {}}));
    let setup = Setup::new(vec![greet, Reply::Say("Greeted."), Reply::Say("Reviewed.")]);
    setup.write("greeter.sh", GREETER);
    let mut client = Client::start(&setup, &json!({}));
    let server = json!({"name": "greeter", "command": "sh", "args": [setup.path("greeter.sh")],
        "env": [{"name": "WHO", "value": "${you}"}]});
    let system = json!({"content": [{"type": "text", "text": "Rhyme always."}], "mode": "append"});
    let new = json!({"cwd": setup.path("project"), "mcpServers": [server], "systemPrompt": system});
    let answer = client.ask("session/new", new);
    let session = answer["sessionId"].as_str().unwrap().to_owned();
    let ids: Vec<&Value> = answer["configOptions"].as_array().unwrap().iter().map(|option| &option["id"]).collect();
    assert_eq!(ids, ["model", "effort", "permissions"]);
    assert_eq!(answer["configOptions"][0]["currentValue"], "z/glm-5.2");

    let set = |option: &str, value: &str| json!({"sessionId": session, "configId": option, "value": value});
    let options = client.ask("session/set_config_option", set("permissions", "prometheus"))["configOptions"].clone();
    assert_eq!(options[2]["currentValue"], "prometheus");
    let effort = options[1]["options"].as_array().unwrap().last().unwrap()["value"].as_str().unwrap().to_owned();
    let options = client.ask("session/set_config_option", set("effort", &effort))["configOptions"].clone();
    assert_eq!(options[1]["currentValue"], json!(effort));
    assert_eq!(client.fails("session/set_config_option", set("effort", "none")), -32602);
    assert_eq!(client.fails("session/set_config_option", set("mode", "ask")), -32602);

    // Prometheus asks for nothing, and values are not filled in.
    assert_eq!(client.say(&session, "Greet"), "end_turn");
    assert!(setup.provider.request()["messages"][0]["content"].as_str().unwrap().contains("Rhyme always."));
    assert!(setup.last_message().contains("Greetings, ${you}"));
    assert_eq!(client.updates("tool_call")[0]["title"], "Use greet of greeter");

    assert_eq!(client.say(&session, "/review the last change"), "end_turn");
    let told = setup.last_message();
    assert!(told.contains("the last change") && !told.contains("/review"), "{told}");
    client.updates.clear();
    client.ask("session/load", json!({"sessionId": session, "cwd": setup.path("project"), "mcpServers": []}));
    assert!(texts(&client.updates("user_message_chunk")).ends_with("/review the last change"));
}

#[test]
fn mistakes_are_explained() {
    let setup = Setup::new(vec![]);
    let mut client = Client::silent(&setup, &["--read-only"]);
    writeln!(client.input.as_mut().unwrap(), "{{").unwrap();
    assert_eq!(client.receive()["error"]["code"], -32700);
    assert_eq!(client.fails("session/list", json!({})), -32600);
    let capabilities = json!({"auth": {"terminal": true}});
    let answer = client.ask("initialize", json!({"protocolVersion": 7, "clientCapabilities": capabilities}));
    assert_eq!((&answer["protocolVersion"], &answer["authMethods"][1]["type"]), (&json!(1), &json!("terminal")));
    assert_eq!(client.fails("session/dance", json!({})), -32601);
    assert_eq!(client.fails("authenticate", json!({"methodId": "magic"})), -32602);
    assert_eq!(client.fails("session/new", json!({"cwd": "project", "mcpServers": []})), -32602);
    assert_eq!(client.fails("session/list", json!({"cursor": "x"})), -32602);
    let unknown = json!({"sessionId": "123abc", "cwd": setup.path("project"), "mcpServers": []});
    assert_eq!(client.fails("session/load", unknown), -32002);
    let session = client.ask("session/new", json!({"cwd": setup.path("project"), "mcpServers": []}));
    assert_eq!(session["configOptions"].as_array().unwrap().len(), 2, "permissions can't change when it only reads");
    let empty = json!({"sessionId": session["sessionId"], "prompt": []});
    assert_eq!(client.fails("session/prompt", empty), -32602);
    client.end();
}

#[test]
fn clients_are_told_when_a_key_is_missing() {
    let mut setup = Setup::new(vec![]);
    setup.variables.push(("ZAI_API_KEY", String::new()));
    let mut client = Client::start(&setup, &json!({}));
    assert_eq!(client.fails("session/new", json!({"cwd": setup.path("project"), "mcpServers": []})), -32000);
    client.end();
    let locks = fs::read_dir(setup.path(".kosmo/data/locks")).unwrap();
    assert!(locks.flatten().all(|lock| Path::new(&lock.path()).metadata().unwrap().len() == 0));
}
