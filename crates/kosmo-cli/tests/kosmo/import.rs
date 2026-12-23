//! The first start after the PHP version.

use std::fs;

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::{connect::GREETER, support::*};

/// Written by the PHP version, see tests/old/make.php there.
const OLD: &str = include_str!("../../../kosmo-store/tests/old/old.sql");

fn old_world(replies: Vec<Reply>, database: &str) -> Setup {
    let mut setup = Setup::new(replies);
    setup.variables.push(("KOSMO_CREDENTIAL_KEY", "only for tests".to_owned()));
    let project = setup.path("project").canonicalize().unwrap();
    setup.write(database, "");
    let sql = OLD.replace("'/project'", &format!("'{}'", project.display()));
    Connection::open(setup.path(database)).unwrap().execute_batch(&sql).unwrap();
    setup
}

#[test]
fn everything_is_there_after_the_update() {
    let greet = json!({"server": "github", "tool": "greet", "arguments": {}});
    let replies = vec![Reply::Say("Still fixed."), Reply::Call("mcp_call", greet), Reply::Say("Done.")];
    let setup = old_world(replies, ".kosmo/data/kosmo.db");
    setup.write("greeter.sh", GREETER);
    let servers = json!({"mcpServers": {"github": {
        "command": "sh", "args": [setup.path("greeter.sh")], "env": {"WHO": "@secret:mcp.github.env.TOKEN"},
    }}});
    setup.write(".kosmo/mcp.json", &servers.to_string());

    let first = setup.run(&["--session", "21f1255f-3809", "--model=z/glm-5.2", "Is it still fixed?"]);
    assert_eq!(stdout(&first), "Still fixed.\n", "{}", stderr(&first));
    assert!(
        stderr(&first).contains("Took over 2 sessions, 5 memories, 1 key, 1 ChatGPT login and 1 MCP secret"),
        "{}",
        stderr(&first)
    );
    let messages = setup.provider.request()["messages"].to_string();
    assert!(messages.contains("Fix the parser") && messages.contains("Größe") && messages.contains("Use make"));

    let second = setup.run(&["Greet", "--yolo", "--model=z/glm-5.2"]);
    assert_eq!((stdout(&second).as_str(), stderr(&second).contains("Took over")), ("Done.\n", false));
    setup.provider.request();
    assert!(setup.last_message().contains("Greetings, mcp-secret"));

    let auth: Value = serde_json::from_str(&fs::read_to_string(setup.path(".kosmo/auth.json")).unwrap()).unwrap();
    assert_eq!(auth["keys"], json!({"z": "key-of-z"}));
    assert_eq!(auth["login"]["codex"]["expires_at"], 1_772_600_767);
    let config = fs::read_to_string(setup.path(".kosmo/config.yaml")).unwrap();
    assert!(config.contains("default_provider: openai") && config.contains("default_model: gpt-5"), "{config}");
    assert!(stdout(&setup.run(&["sessions"])).contains("Parser"));
    assert!(stdout(&setup.run(&["import"])).contains("nothing new"));
}

#[test]
fn a_damaged_database_is_no_obstacle() {
    let setup = Setup::new(vec![Reply::Say("Hello."), Reply::Say("Hello.")]);
    setup.write(".kosmokrator/data/kosmokrator.db", "damaged");
    let first = setup.run(&["Hi"]);
    assert_eq!(stdout(&first), "Hello.\n");
    assert!(stderr(&first).contains("To try it again, run `kosmo import`."), "{}", stderr(&first));
    assert!(!stderr(&setup.run(&["Hi"])).contains("import"));
    assert!(!setup.run(&["import"]).status.success());

    let other = old_world(Vec::new(), "copy.db");
    assert!(stderr(&other.run(&["import"])).contains("There is no database of an earlier version."));
    let file = other.path("copy.db");
    assert!(stdout(&other.run(&["import", file.to_str().unwrap()])).contains("Took over 2 sessions"));
}

#[test]
fn secrets_of_servers_can_be_forgotten() {
    let setup = Setup::new(Vec::new());
    assert!(stderr(&setup.run(&["mcp", "secret", "token"])).contains("nothing changed"));
    let mut command = setup.command(&["mcp", "secret", "token"]);
    let file = setup.path("input");
    fs::write(&file, "Bearer x\n").unwrap();
    let saved = command.stdin(fs::File::open(file).unwrap()).output().unwrap();
    assert!(stdout(&saved).contains("${KOSMO_SECRET:token}"));
    assert!(fs::read_to_string(setup.path(".kosmo/auth.json")).unwrap().contains("\"token\": \"Bearer x\""));
    assert!(stdout(&setup.run(&["mcp", "secret", "token", "--remove"])).contains("forgotten"));
}
