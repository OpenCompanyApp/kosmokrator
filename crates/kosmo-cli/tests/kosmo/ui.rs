//! The interface, as people use it.

use std::{fs, time::Duration};

use serde_json::json;

use crate::{
    screen::{ENTER, ESCAPE, Screen},
    support::*,
};

#[test]
fn a_conversation() {
    let setup = Setup::new(vec![
        Reply::Call("file_edit", json!({"path": "notes.txt", "old_string": "hello", "new_string": "goodbye"})),
        Reply::Say("It says **goodbye** now."),
        Reply::Say("The end."),
    ]);
    fs::write(setup.path("project/notes.txt"), "hello\n").unwrap();
    let mut screen = Screen::start(&setup, &[]);
    screen.shows("Ruler of the Cosmos");
    screen.shows("GLM-5.2");
    screen.send("Say goodbye");
    screen.send(ENTER);
    screen.shows("❯ Say goodbye");
    screen.shows("Edit  notes.txt");
    screen.shows("goodbye");
    screen.shows("It says goodbye now.");
    assert_eq!(fs::read_to_string(setup.path("project/notes.txt")).unwrap(), "goodbye\n");

    // The whole answer again, for another program.
    screen.send("/copy\r");
    screen
        .wait("clipboard", |screen| screen.terminal.written.contains("\x1b]52;c;SXQgc2F5cyAqKmdvb2RieWUqKiBub3cu\x07"));

    screen.send("/quit\r");
    let (code, text) = screen.end();
    assert_eq!(code, Some(0));
    let id = text.split("--session ").nth(1).expect("how to go on").split_whitespace().next().unwrap().to_owned();

    let mut screen = Screen::start(&setup, &["--session", &id]);
    screen.shows("It says goodbye now.");
    // Up brings back what was written before.
    screen.send("\x1b[A\x1b[A\x1b[F!\r");
    screen.shows("❯ Say goodbye!");
    screen.shows("The end.");
}

#[test]
fn asks_before_it_leaves_the_sandbox() {
    let command = json!({"command": "git push nowhere"});
    let setup = Setup::new(vec![
        Reply::Call("bash", command.clone()),
        Reply::Say("It failed."),
        Reply::Call("bash", command),
        Reply::Say("Fine."),
    ]);
    let mut screen = Screen::start(&setup, &[]);
    screen.send("Push\r");
    screen.shows("Bash: may I?");
    screen.shows("git push nowhere");
    assert!(!screen.text().contains(": recipes"), "the question has the keyboard");
    screen.send("y");
    screen.shows("It failed.");
    setup.provider.request();
    assert!(setup.last_message().contains("nowhere"));

    screen.send("Again\r");
    screen.shows("may I?");
    screen.send("\x1b[A");
    screen.send("not today\r");
    screen.shows("Fine.");
    setup.provider.request();
    assert!(setup.last_message().contains("not today"));
}

#[test]
fn what_was_said_while_it_works_is_read_next() {
    let setup = Setup::new(vec![
        Reply::Call("bash", json!({"command": "while [ ! -e go ]; do sleep 0.05; done"})),
        Reply::Say("Both done."),
        Reply::Hang,
    ]);
    let mut screen = Screen::start(&setup, &[]);
    screen.send("First\r");
    screen.shows("Bash  while");
    screen.send("Second\r");
    screen.shows("❯ Second");
    fs::write(setup.path("project/go"), "").unwrap();
    screen.shows("Both done.");
    setup.provider.request();
    assert_eq!(setup.last_message(), "Second");
    assert_eq!(screen.text().matches("❯ Second").count(), 1);

    screen.send("Third\r");
    screen.shows("Esc interrupts");
    setup.provider.request();
    screen.send(ESCAPE);
    screen.shows("Interrupted.");
    // Ctrl+C clears the text first, and needs to be pressed twice to leave.
    screen.send("draft\x1b[99;5u");
    screen.hides("draft");
    screen.send("\x1b[99;5u");
    screen.shows("again leaves");
    screen.send("\x1b[99;5u");
    assert_eq!(screen.end().0, Some(0));
}

#[test]
fn shows_what_agents_do() {
    let setup = Setup::with(Provider::answering(|request| {
        let messages = request["messages"].as_array().unwrap();
        let has = |text: &str| messages.iter().any(|m| m["content"].as_str().is_some_and(|c| c.contains(text)));
        match () {
            () if has("Count the stars") && messages.len() <= 2 => {
                Reply::Call("bash", json!({"command": "while [ ! -e go ]; do sleep 0.05; done"}))
            }
            () if has("Count the stars") => Reply::Say("There are seven."),
            () if has("There are seven.") => Reply::Say("Seven, says mira."),
            () => {
                Reply::Call("agent", json!({"agents": [{"id": "mira", "role": "explore", "task": "Count the stars"}]}))
            }
        }
    }));
    let mut screen = Screen::start(&setup, &[]);
    screen.send("How many stars?\r");
    screen.shows("0 of 1 done · 1 at work");
    screen.shows("◉ Swarm  1 at work");
    screen.send("\x13");
    screen.shows("Enter opens · m message");
    screen.send(ENTER);
    screen.shows("Esc goes back");
    screen.shows("Bash  while");
    assert!(!screen.text().contains("How many stars?"));
    fs::write(setup.path("project/go"), "").unwrap();
    screen.shows("There are seven.");
    screen.send(ESCAPE);
    screen.shows("How many stars?");
    screen.shows("Seven, says mira.");
    screen.shows("1 of 1 done");
}

#[test]
fn settings_and_models_can_be_changed() {
    let setup = Setup::new(vec![Reply::Say("Hi.")]);
    setup.write(".kosmo/config.yaml", "# mine\nui:\n  intro: false\n");
    let mut screen = Screen::start(&setup, &[]);
    screen.send("/settings\r");
    screen.shows("Kept in ~/.kosmo/config.yaml");
    screen.send("agents at once\r");
    screen.shows("nothing means 10");
    screen.send("500\r");
    screen.shows("Give a whole number from 1 to 100.");
    screen.send("\x7f\r");
    screen.shows("50  How many agents");
    assert_eq!(
        fs::read_to_string(setup.path(".kosmo/config.yaml")).unwrap(),
        "# mine\nui:\n  intro: false\nagent:\n  subagent_concurrency: 50\n"
    );
    screen.send(ESCAPE);
    screen.hides("Kept in");

    screen.send("/effort low\r");
    screen.shows("GLM-5.2 · low");
    // A model whose key is missing asks for it.
    screen.send("/model\r");
    screen.shows("Which model?");
    screen.send("opus 5.5\r");
    screen.shows("The API key for anthropic");
    screen.send("sk-secret\r");
    screen.shows("Opus 5.5 · low");
    assert!(!screen.terminal.written.contains("sk-secret"));
    assert!(fs::read_to_string(setup.path(".kosmo/auth.json")).unwrap().contains("sk-secret"));
}

#[test]
fn quick_keys_reach_what_comes_after_a_dialog() {
    let setup = Setup::new(Vec::new());
    let mut screen = Screen::start(&setup, &[]);
    screen.send("/settings\r");
    screen.shows("Kept in ~/.kosmo/config.yaml");
    screen.send(&format!("{ESCAPE}still here"));
    screen.shows(" still here");
}

#[test]
fn starts_again_with_another_session() {
    let setup = Setup::new(vec![Reply::Say("One."), Reply::Say("Two.")]);
    let mut screen = Screen::start(&setup, &[]);
    screen.send("First question\r");
    screen.shows("One.");
    screen.send("/new\r");
    screen.starts_again();
    assert!(!screen.text().contains("One."));
    screen.send("Second question\r");
    screen.shows("Two.");
    screen.send("/resume\r");
    screen.shows("Which session?");
    screen.shows("First question");
    screen.send(ENTER);
    screen.shows("One.");
    screen.hides("Two.");
}

#[test]
fn trusts_a_project_after_a_look() {
    let setup = Setup::new(vec![Reply::Call("bash", json!({"command": "git push nowhere"})), Reply::Say("Done.")]);
    setup.write("project/.kosmo.yaml", "permissions: {allow: ['git push *']}");
    let mut screen = Screen::start(&setup, &[]);
    screen.shows("Ignored permissions.allow");
    screen.send("/trust\r");
    screen.shows("Trust this project?");
    screen.shows("allow: ['git push *']");
    screen.send("t");
    screen.starts_again();
    assert!(!screen.text().contains("Ignored"));
    screen.send("Push\r");
    screen.shows("Done.");
}

#[test]
fn asks_for_a_key_first() {
    let setup = Setup::new(vec![Reply::Say("Hi.")]);
    let mut screen = {
        let mut screen = Screen::open(&setup, &["--provider", "openai"]);
        screen.shows("Which provider do you have a key or");
        screen.send("\x1b[?0u");
        screen
    };
    screen.send(ESCAPE);
    screen.shows(": recipes");
    screen.send("Hello\r");
    screen.shows("Which provider");
    screen.send("z.ai\r");
    screen.shows("The API key for");
    screen.send(ESCAPE);
    screen.shows("Hello");
}

#[test]
fn stays_in_the_scrollback_or_line_by_line() {
    let setup = Setup::new(vec![Reply::Say("One."), Reply::Say("Two."), Reply::Say("Three.")]);
    let mut screen = Screen::start(&setup, &["--inline"]);
    screen.send("First\r");
    screen.shows("One.");
    assert!(!screen.terminal.written.contains("\x1b[?1049h"));
    screen.send("/quit\r");
    let (_, text) = screen.end();
    assert!(text.contains("❯ First") && text.contains("One."), "{text}");

    let mut screen = Screen::open(&setup, &["--plain"]);
    screen.shows("/quit to leave");
    screen.send("Second\n");
    screen.shows("Two.");
    screen.send("/quit\n");
    screen.end();
}

#[test]
fn tells_how_the_cosmos_began() {
    let setup = Setup::new(vec![]);
    let mut screen = Screen::start(&setup, &["--no-animation"]);
    screen.send("/theogony\r");
    screen.shows("The planets found their orbits. The cosmos breathed.");
    screen.send("x");
    screen.shows(": recipes");
    std::thread::sleep(Duration::from_millis(50));
    assert!(!screen.text().contains("orbits"));
}

#[test]
fn mentions_files_and_uses_another_editor() {
    let setup = Setup::new(vec![Reply::Say("Fine.")]);
    setup.write("project/src/main.rs", "");
    setup.write("project/secret.log", "");
    setup.write("project/.gitignore", "*.log\n");
    setup.write("editor", "#!/bin/sh\nprintf 'with care' >> \"$2\"\n");
    let mut screen = Screen::start(&setup, &[]);
    screen.send("Look at @");
    screen.shows("@src/main.rs");
    assert!(!screen.text().contains("secret.log"));
    screen.send("mai\t");
    screen.send("\x07");
    screen.shows("Look at @src/main.rs with care");
    screen.send(ENTER);
    screen.shows("Fine.");
    assert_eq!(setup.last_message(), "Look at @src/main.rs with care");
}

#[test]
fn ends_politely_when_it_is_told_to() {
    let setup = Setup::new(vec![]);
    let screen = Screen::start(&setup, &[]);
    screen.signal("TERM");
    let (code, _) = screen.end();
    assert_eq!(code, Some(128 + 15));
}
