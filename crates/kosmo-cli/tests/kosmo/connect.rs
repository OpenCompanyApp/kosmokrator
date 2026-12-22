//! MCP servers and the ChatGPT login.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::Stdio,
    sync::{Arc, Mutex},
};

use serde_json::json;

use crate::{
    screen::{ENTER, ESCAPE, Screen},
    support::*,
};

/// An MCP server with one tool that greets.
pub const GREETER: &str = r#"
while read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *server/discover*) answer='{"supportedVersions":["2026-07-28"]}' ;;
    *tools/list*) answer='{"tools":[{"name":"greet","description":"Greets somebody","inputSchema":{"type":"object"}}]}' ;;
    *tools/call*) answer='{"resultType":"complete","content":[{"type":"text","text":"Greetings, '$WHO'"}]}' ;;
    *) continue ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$answer"
done
"#;

fn greet() -> Reply {
    Reply::Call("mcp_call", json!({"server": "greeter", "tool": "greet", "arguments": {"warm": true}}))
}

#[test]
fn agents_use_mcp_servers() {
    let setup = Setup::new(vec![
        Reply::Call("mcp_find", json!({"query": "greet"})),
        greet(),
        Reply::Say("Done."),
        greet(),
        Reply::Say("Refused."),
    ]);
    setup.write("greeter.sh", GREETER);
    let script = setup.path("greeter.sh");
    let add = ["mcp", "add", "greeter", "--env", "WHO=cosmos", "--", "sh", script.to_str().unwrap()];
    assert!(stdout(&setup.run(&add)).contains("greeter is in"));
    assert!(stdout(&setup.run(&["mcp"])).contains("greeter  sh "));
    assert_eq!(stdout(&setup.run(&["mcp", "tools"])), "greeter:\n  greet  Greets somebody\n");

    assert_eq!(stdout(&setup.run(&["Greet", "--yolo"])), "Done.\n");
    let tools = setup.provider.request()["tools"].to_string();
    assert!(tools.contains("mcp_find") && !tools.contains("Greets somebody"), "tools are looked up when needed");
    assert!(setup.last_message().contains("Greets somebody"));
    assert!(setup.last_message().contains("Greetings, cosmos"));

    // Nobody can be asked here.
    assert_eq!(stdout(&setup.run(&["Greet"])), "Refused.\n");
    setup.provider.request();
    assert!(!setup.last_message().contains("Greetings"));

    assert!(stdout(&setup.run(&["mcp", "remove", "greeter"])).contains("greeter is gone"));
    assert!(stderr(&setup.run(&["mcp", "remove", "greeter"])).contains("no such server"));
}

#[test]
fn servers_of_a_project_wait_for_trust() {
    let setup = Setup::new(vec![greet(), Reply::Say("Done.")]);
    setup.write("project/greeter.sh", &format!("touch started\n{GREETER}"));
    let servers = json!({"mcpServers": {"greeter": {"command": "sh", "args": ["greeter.sh"], "env": {"WHO": "you"}}}});
    setup.write("project/.mcp.json", &servers.to_string());
    let mut screen = Screen::start(&setup, &[]);
    screen.shows("Left out these MCP servers of the project, because they are not trusted: greeter.");
    screen.send("/mcp\r");
    screen.shows("This project has some that are not trusted yet");
    screen.send(ESCAPE);
    screen.hides("not trusted yet");
    assert!(!setup.path("project/started").exists());

    screen.send("/trust\r");
    screen.shows("The MCP server greeter:");
    screen.shows("\"WHO\": \"you\"");
    screen.send("t");
    screen.starts_again();
    screen.send("/mcp\r");
    screen.shows("greeter  1 tool");
    screen.send(ENTER);
    screen.shows("greet Greets somebody");
    screen.send(ESCAPE);
    screen.shows("MCP servers");
    screen.send(ESCAPE);
    screen.hides("MCP servers");

    screen.send("Greet\r");
    screen.shows("may I?");
    screen.shows("greet of greeter");
    screen.shows("{\"warm\":true}");
    screen.send("y");
    screen.shows("Done.");
    setup.provider.request();
    assert!(setup.last_message().contains("Greetings, you"));

    // Another definition is another server.
    setup.write("project/.mcp.json", &servers.to_string().replace("greeter.sh", "other.sh"));
    assert!(stdout(&setup.run(&["trust", "--status"])).contains("MCP server greeter: not trusted"));
}

/// Stands in for OpenAI: signs anybody in, and answers when the token is the newest one.
fn openai() -> (String, Arc<Mutex<Vec<String>>>) {
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = log.clone();
    let url = website(move |asked| {
        let mut log = seen.lock().unwrap();
        let tokens = log.iter().filter(|line| line.starts_with("POST /oauth/token")).count();
        match asked.what.as_str() {
            "POST /oauth/token" => {
                log.push(format!("{} {}", asked.what, asked.body));
                // {"email": "a@example.com", "https://api.openai.com/auth": {"chatgpt_account_id": "acc"}}
                let id = "e30.eyJlbWFpbCI6ICJhQGV4YW1wbGUuY29tIiwgImh0dHBzOi8vYXBpLm9wZW5haS5jb20vYXV0aCI6IHsiY2hhdGd\
                          wdF9hY2NvdW50X2lkIjogImFjYyJ9fQ.sig";
                let token = format!("token-{}", tokens + 1);
                let answer =
                    json!({"access_token": token, "refresh_token": "again", "id_token": id, "expires_in": 3600});
                (200, "application/json", answer.to_string())
            }
            "POST /responses" if asked.head.contains("authorization: bearer token-2") => {
                assert!(asked.head.contains("chatgpt-account-id: acc"), "{}", asked.head);
                let item = json!({"type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": "Hi from Codex."}]});
                let usage = json!({"input_tokens": 5, "output_tokens": 2});
                let events = [
                    json!({"type": "response.output_text.delta", "delta": "Hi from Codex."}),
                    json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
                    json!({"type": "response.completed", "response": {"status": "completed", "usage": usage}}),
                ];
                (200, "text/event-stream", events.iter().map(|event| format!("data: {event}\n\n")).collect())
            }
            "POST /responses" => (401, "application/json", "{}".to_owned()),
            what => {
                log.push(what.to_owned());
                (200, "application/json", "{}".to_owned())
            }
        }
    });
    (url, log)
}

fn field<'a>(address: &'a str, name: &str) -> &'a str {
    let (_, value) = address.split_once(&format!("{name}=")).unwrap_or_else(|| panic!("no {name} in {address}"));
    value.split(['&', '\n', ' ']).next().unwrap()
}

/// Where the login page sends the browser.
fn redirect(address: &str) -> String {
    let back = field(address, "redirect_uri").replace("%3A", ":").replace("%2F", "/");
    format!("{back}?code=secret-code&state={}", field(address, "state"))
}

#[test]
fn a_chatgpt_account_works() {
    let (url, log) = openai();
    let mut setup = Setup::new(vec![]);
    setup.variables = vec![("KOSMO_CODEX_ISSUER", url.clone()), ("KOSMO_BASE_URL", url)];
    assert!(stderr(&setup.run(&["Hi", "--provider", "codex"])).contains("kosmo login codex"));

    let mut login = setup.command(&["login", "codex"]).stdin(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(login.stdout.take().unwrap()).lines().map(Result::unwrap);
    let address = lines.find(|line| line.starts_with("http")).unwrap();
    assert!(visit(&redirect(&address)).contains("Signed in"));
    assert_eq!(lines.last().unwrap(), "Signed in as a@example.com.");
    assert!(login.wait().unwrap().success());
    assert!(stdout(&setup.run(&["login"])).contains("signed in"));

    // The first token doesn't work any more, so it is renewed on the way.
    assert_eq!(stdout(&setup.run(&["Hi", "--provider", "codex"])), "Hi from Codex.\n");
    let tokens = log.lock().unwrap().clone();
    assert!(tokens[0].contains("code=secret-code") && tokens[1].contains("refresh_token"), "{tokens:?}");
    assert_eq!(tokens.len(), 2);

    assert_eq!(stdout(&setup.run(&["logout", "codex"])), "It is forgotten.\n");
    assert_eq!(log.lock().unwrap().last().unwrap(), "POST /oauth/revoke");
    assert!(!fs::read_to_string(setup.path(".kosmo/auth.json")).unwrap().contains("token-"));
}

#[test]
fn signs_in_from_the_interface() {
    let (url, log) = openai();
    // As if the first token were used up already.
    log.lock().unwrap().push("POST /oauth/token".to_owned());
    let mut setup = Setup::new(vec![]);
    setup.variables = vec![
        ("KOSMO_CODEX_ISSUER", url.clone()),
        ("KOSMO_BASE_URL", url),
        // A browser that opens nothing.
        ("BROWSER", "true".to_owned()),
    ];
    let mut screen = Screen::open(&setup, &["--provider", "codex"]);
    screen.shows("a key or an account");
    screen.send("codex\r");
    screen.shows("Log in to ChatGPT");
    screen.shows("Paste its address");
    let shown: String = screen.text().lines().map(|line| line.trim_matches([' ', '│', '┃'])).collect();
    screen.send("nonsense\r");
    screen.shows("not the address of that page");
    screen.send(&format!("{}{}\r", "\x7f".repeat(8), redirect(&shown)));
    screen.shows("Logged in to ChatGPT as a@example.com.");
    screen.send("Hello\r");
    screen.shows("Hi from Codex.");
}

#[test]
fn keys_can_be_entered_in_the_shell() {
    let setup = Setup::new(vec![]);
    let mut login = setup.command(&["login", "anthropic"]).stdin(Stdio::piped()).spawn().unwrap();
    login.stdin.take().unwrap().write_all(b"sk-1\n").unwrap();
    assert_eq!(stdout(&login.wait_with_output().unwrap()), "The key for Anthropic is saved.\n");
    let list = stdout(&setup.run(&["login"]));
    assert!(list.lines().any(|line| line.starts_with("anthropic") && line.contains("has a key")), "{list}");
    assert!(!list.contains("sk-1"));
    assert_eq!(stdout(&setup.run(&["logout", "anthropic"])), "It is forgotten.\n");
}
