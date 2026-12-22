use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use kosmo_agent::{Action, AgentId, Tool, ToolContext, ToolError, ToolOutput};
use kosmo_tools::{Bash, FileRead};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

fn context(folder: &TempDir) -> ToolContext {
    ToolContext::new(AgentId::main(), folder.path().canonicalize().unwrap())
}

async fn read(folder: &TempDir, arguments: Value) -> Result<String, String> {
    FileRead.run(arguments, &context(folder)).await.map(|output| output.text).map_err(|ToolError(text)| text)
}

async fn bash(folder: &TempDir, arguments: Value) -> ToolOutput {
    Bash::new(folder.path().join("outputs")).run(arguments, &context(folder)).await.unwrap()
}

async fn wait_for(path: &Path) -> String {
    for _ in 0..500 {
        if let Ok(text) = fs::read_to_string(path)
            && text.ends_with('\n')
        {
            return text.trim().to_owned();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{} did not appear", path.display());
}

fn is_running(process: &str) -> bool {
    let output = std::process::Command::new("ps").args(["-o", "stat=", "-p", process]).output().unwrap();
    let state = String::from_utf8(output.stdout).unwrap();
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

async fn wait_until_gone(process: &str) {
    for _ in 0..500 {
        if !is_running(process) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("process {process} is still running");
}

#[tokio::test]
async fn reads_files_in_parts() {
    let folder = tempdir().unwrap();
    fs::write(folder.path().join("a.txt"), "one\r\ntwo\nthree\nfour").unwrap();
    assert_eq!(read(&folder, json!({"path": "a.txt"})).await.unwrap(), "1\tone\n2\ttwo\n3\tthree\n4\tfour");
    assert_eq!(
        read(&folder, json!({"path": "./x/../a.txt", "offset": 2, "limit": 1})).await.unwrap(),
        "2\ttwo\n[Lines 3 to 4 are not shown. Continue with offset 3.]"
    );
    assert_eq!(read(&folder, json!({"path": "a.txt", "offset": 9})).await.unwrap_err(), "a.txt has only 4 lines.");
}

#[tokio::test]
async fn long_lines_and_files_are_cut() {
    let folder = tempdir().unwrap();
    // The cut falls inside a two-byte character.
    fs::write(folder.path().join("long"), format!("x{}\nnext\n", "é".repeat(5000))).unwrap();
    let text = read(&folder, json!({"path": "long"})).await.unwrap();
    assert!(text.contains("é [line cut]\n2\tnext") && !text.contains('\u{fffd}'), "{text}");

    fs::write(folder.path().join("exact"), format!("{}\nnext\n", "x".repeat(2000))).unwrap();
    let text = read(&folder, json!({"path": "exact"})).await.unwrap();
    assert!(!text.contains("cut") && text.ends_with("\n2\tnext"), "{text}");

    fs::write(folder.path().join("big"), format!("{}\n", "x".repeat(1000)).repeat(500)).unwrap();
    let text = read(&folder, json!({"path": "big"})).await.unwrap();
    assert!(text.len() < 102_000 && text.contains("to 500 are not shown"));
}

#[tokio::test]
async fn explains_what_cannot_be_read() {
    let folder = tempdir().unwrap();
    fs::write(folder.path().join("binary"), b"\x7fELF\0\0").unwrap();
    fs::write(folder.path().join("empty"), "").unwrap();
    assert!(read(&folder, json!({"path": "missing"})).await.unwrap_err().contains("does not exist"));
    assert!(read(&folder, json!({"path": "."})).await.unwrap_err().contains("folder"));
    assert!(read(&folder, json!({"path": "binary"})).await.unwrap_err().contains("binary"));
    assert!(read(&folder, json!({"path": "/dev/zero"})).await.unwrap_err().contains("regular"));
    assert!(read(&folder, json!({"path": "empty"})).await.unwrap().contains("empty"));
}

#[test]
fn tools_declare_what_they_touch() {
    let folder = tempdir().unwrap();
    let context = context(&folder);
    let actions = FileRead.actions(&json!({"path": "../a"}), &context).unwrap();
    assert_eq!(actions, [Action::Read { path: context.directory.parent().unwrap().join("a") }]);
    let actions = Bash::new("outputs").actions(&json!({"command": "ls"}), &context).unwrap();
    assert_eq!(actions, [Action::Command { command: "ls".into() }]);
    assert!(Bash::new("outputs").actions(&json!({"cmd": "ls"}), &context).is_err());
}

#[tokio::test]
async fn runs_commands_in_the_folder() {
    let folder = tempdir().unwrap();
    let output = bash(&folder, json!({"command": "pwd; echo error >&2; echo last"})).await;
    let expected = format!("{}\nerror\nlast", folder.path().canonicalize().unwrap().display());
    assert_eq!(output, ToolOutput { text: expected, is_error: false });

    let output = bash(&folder, json!({"command": "echo bad; exit 3"})).await;
    assert_eq!(output, ToolOutput { text: "bad\n\nExit code: 3".into(), is_error: true });
    assert_eq!(bash(&folder, json!({"command": "true"})).await.text, "(No output.)");
    assert_eq!(bash(&folder, json!({"command": "kill -9 $$"})).await.text, "Ended by signal 9.");
}

#[tokio::test]
async fn commands_cannot_reach_the_terminal() {
    let folder = tempdir().unwrap();
    let output = bash(&folder, json!({"command": "cat; read x < /dev/tty", "timeout": 5})).await;
    assert!(output.is_error && !output.text.contains("Stopped after"), "{}", output.text);
}

#[tokio::test]
async fn a_timeout_keeps_the_output() {
    let folder = tempdir().unwrap();
    let output = bash(&folder, json!({"command": "echo started; sleep 60", "timeout": 1})).await;
    assert!(output.is_error && output.text.starts_with("started\n\nStopped after 1 seconds."), "{}", output.text);
}

#[tokio::test]
async fn background_processes_end_with_the_command() {
    let folder = tempdir().unwrap();
    let started = Instant::now();
    let output = bash(&folder, json!({"command": "sleep 60 & echo $!"})).await;
    assert!(started.elapsed() < Duration::from_secs(10));
    wait_until_gone(&output.text).await;
}

#[tokio::test]
async fn cancelling_stops_everything_the_command_started() {
    let folder = tempdir().unwrap();
    // The inner shell ignores the polite signal.
    let command = "bash -c 'trap \"\" TERM; echo $$ > pid; while true; do sleep 1; done'";
    let context = context(&folder);
    let tool = Bash::new(folder.path().join("outputs"));
    let process = {
        let call = tool.run(json!({"command": command}), &context);
        tokio::pin!(call);
        let pid = folder.path().join("pid");
        tokio::select! {
            _ = &mut call => panic!("the command ended by itself"),
            process = wait_for(&pid) => process,
        }
    };
    wait_until_gone(&process).await;
}

#[tokio::test]
async fn huge_output_is_bounded() {
    let folder = tempdir().unwrap();
    let output = bash(&folder, json!({"command": "seq 1 200000"})).await;
    assert!(!output.is_error && output.text.len() < 51_000);
    assert!(output.text.starts_with("1\n2\n") && output.text.ends_with("\n200000"));
    let file = fs::read_dir(folder.path().join("outputs")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(fs::read_to_string(file).unwrap().lines().count(), 200_000);
}

#[tokio::test]
async fn reports_progress() {
    let folder = tempdir().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut context = context(&folder);
    context.on_progress({
        let seen = seen.clone();
        move |text| seen.lock().unwrap().push(text)
    });
    let command = "echo one; sleep 0.5; echo two; sleep 0.5";
    Bash::new(folder.path()).run(json!({"command": command}), &context).await.unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen.contains(&"one".to_owned()) && seen.contains(&"one\ntwo".to_owned()), "{seen:?}");
}
