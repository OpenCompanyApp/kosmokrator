use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures_util::future::BoxFuture;
use kosmo_agent::{
    Action, AgentEvent, AgentId, Answer, Question, Reach, Tool, ToolContext, ToolError, ToolHost, ToolOutput,
};
use kosmo_guard::{Guard, GuardOptions, Rules};
use kosmo_tools::{Bash, FileEdit, FileRead, FileWrite, Glob, Grep, Jobs, SeenFiles, ShellOutput, ShellStop};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

fn context(folder: &TempDir) -> ToolContext {
    ToolContext::new(AgentId::main(), folder.path().canonicalize().unwrap())
}

async fn read(folder: &TempDir, arguments: Value) -> Result<String, String> {
    text(&FileRead::new(SeenFiles::default()), arguments, &context(folder)).await
}

async fn text(tool: &dyn Tool, arguments: Value, context: &ToolContext) -> Result<String, String> {
    tool.run(arguments, context).await.map(|output| output.text).map_err(|ToolError(text)| text)
}

/// Without a sandbox; that has its own tests.
fn guard(folder: &TempDir) -> Guard {
    Guard::new(GuardOptions {
        project: folder.path().canonicalize().unwrap(),
        home: None,
        data: folder.path().join("kosmo"),
        rules: Rules::default(),
        sandbox: None,
        read_only: false,
    })
}

fn shell(folder: &TempDir) -> (Bash, Jobs) {
    let jobs = Jobs::new(folder.path().join("outputs"));
    (Bash::new(guard(folder), jobs.clone()), jobs)
}

/// Collects what tools tell their agent.
#[derive(Default)]
struct Host {
    progress: Mutex<Vec<String>>,
    notices: Mutex<Vec<String>>,
}

impl ToolHost for Host {
    fn emit(&self, event: AgentEvent) {
        if let AgentEvent::ToolProgress { text, .. } = event {
            self.progress.lock().unwrap().push(text);
        }
    }

    fn notify(&self, text: String) {
        self.notices.lock().unwrap().push(text);
    }

    fn ask(&self, _: Question) -> BoxFuture<'_, Option<Answer>> {
        Box::pin(std::future::ready(None))
    }
}

async fn bash(folder: &TempDir, arguments: Value) -> ToolOutput {
    shell(folder).0.run(arguments, &context(folder)).await.unwrap()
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
    let actions = FileRead::new(SeenFiles::default()).actions(&json!({"path": "../a"}), &context).unwrap();
    assert_eq!(actions, [Action::Read { path: context.directory.parent().unwrap().join("a") }]);
    let (bash, _) = shell(&folder);
    let actions = bash.actions(&json!({"command": "ls"}), &context).unwrap();
    assert_eq!(actions, [Action::command("ls")]);
    let outside = json!({"command": "ls", "access": "network", "reason": "x"});
    let Action::Command { reach, .. } = &bash.actions(&outside, &context).unwrap()[0] else { panic!() };
    assert_eq!(*reach, Reach::Network);
    assert!(bash.actions(&json!({"command": "ls", "access": "full"}), &context).is_err(), "needs a reason");
    assert!(bash.actions(&json!({"cmd": "ls"}), &context).is_err());
}

#[tokio::test]
async fn runs_commands_in_the_folder() {
    let folder = tempdir().unwrap();
    let output = bash(&folder, json!({"command": "pwd; echo error >&2; echo last"})).await;
    let expected = format!("{}\nerror\nlast", folder.path().canonicalize().unwrap().display());
    assert_eq!(output, ToolOutput::from(expected));

    let output = bash(&folder, json!({"command": "echo bad; exit 3"})).await;
    assert_eq!(output, ToolOutput { text: "bad\n\nExit code: 3".into(), is_error: true, ..Default::default() });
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
    let (tool, _) = shell(&folder);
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
    let host = Arc::new(Host::default());
    let context = context(&folder).with_host(host.clone());
    let command = "echo one; sleep 0.5; echo two; sleep 0.5";
    shell(&folder).0.run(json!({"command": command}), &context).await.unwrap();
    let seen = host.progress.lock().unwrap();
    assert!(seen.contains(&"one".to_owned()) && seen.contains(&"one\ntwo".to_owned()), "{seen:?}");
}

#[tokio::test]
async fn background_commands_go_on_and_report_back() {
    let folder = tempdir().unwrap();
    let host = Arc::new(Host::default());
    let context = context(&folder).with_host(host.clone());
    let (bash, jobs) = shell(&folder);
    let start =
        async |command: &str| text(&bash, json!({"command": command, "background": true}), &context).await.unwrap();
    let output = ShellOutput::new(jobs.clone());

    let started = start("echo ready; read line; echo got $line; sleep 1; echo bye; exit 3").await;
    assert!(started.contains("id 1") && started.contains("ready"), "{started}");
    let answer = text(&output, json!({"id": 1, "input": "hello\n"}), &context).await.unwrap();
    assert_eq!(answer, "ready\ngot hello\n\nStill running.");
    for _ in 0..500 {
        if !host.notices.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let notice = host.notices.lock().unwrap().pop().expect("a notice");
    assert!(notice.contains("Exit code: 3") && notice.ends_with("bye"), "{notice}");
    assert_eq!(text(&output, json!({"id": 1}), &context).await.unwrap(), "bye\n\nExit code: 3");

    assert!(start("echo quick").await.contains("ended already"));
    assert!(text(&output, json!({"id": 9}), &context).await.unwrap_err().contains("Known ids: 1, 2"));

    let process = start("echo $$; sleep 60").await.lines().last().unwrap().to_owned();
    let stopped = text(&ShellStop::new(jobs.clone()), json!({"id": 3}), &context).await.unwrap();
    assert!(stopped.ends_with("Stopped."), "{stopped}");
    wait_until_gone(&process).await;
    assert!(host.notices.lock().unwrap().is_empty(), "nothing the agent knows already");

    // Whatever still runs ends with the agent.
    let process = start("echo $$; sleep 60").await.lines().last().unwrap().to_owned();
    drop((bash, jobs, output));
    wait_until_gone(&process).await;
}

#[tokio::test]
async fn files_are_not_overwritten_unseen() {
    let folder = tempdir().unwrap();
    let context = context(&folder);
    let seen = SeenFiles::default();
    let (reader, writer, editor) =
        (FileRead::new(seen.clone()), FileWrite::new(seen.clone()), FileEdit::new(seen.clone()));
    let write = async |content: &str| text(&writer, json!({"path": "a/b", "content": content}), &context).await;
    assert_eq!(write("one\n").await.unwrap(), "Created a/b (+1 −0 lines).");
    write("two\n").await.unwrap();
    text(&editor, json!({"path": "a/b", "old_string": "two", "new_string": "2"}), &context).await.unwrap();
    write("three\n").await.unwrap();
    fs::write(folder.path().join("a/b"), "by someone else\n").unwrap();
    assert!(write("four\n").await.unwrap_err().contains("has changed"));
    text(&reader, json!({"path": "a/b"}), &context).await.unwrap();
    write("four\n").await.unwrap();
    fs::write(folder.path().join("new"), "x").unwrap();
    let blind = json!({"path": "new", "content": "y"});
    assert!(text(&writer, blind, &context).await.unwrap_err().contains("haven't read"));
}

#[tokio::test]
async fn searches_skip_ignored_and_secret_files() {
    let folder = tempdir().unwrap();
    let put = |name: &str, content: &str| {
        let path = folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    };
    put(".gitignore", "target\n");
    put("target/out.rs", "fn needle() {}");
    put(".env", "needle=1");
    put(".git/config", "needle");
    put(".github/ci.yml", "needle: 1");
    put("src/a.rs", "one\nfn needle() {}\nthree\n");
    put("src/deep/b.rs", "// Needle\n");
    put("src/c.txt", "needle\n");
    put("bin", "needle\0");
    let context = context(&folder);
    let grep = async |arguments| text(&Grep::new(guard(&folder)), arguments, &context).await.unwrap();
    let glob = async |arguments| {
        let found = text(&Glob::new(guard(&folder)), arguments, &context).await.unwrap();
        let mut lines: Vec<String> = found.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    };

    assert_eq!(
        grep(json!({"pattern": "needle"})).await,
        ".github/ci.yml:1:needle: 1\nsrc/a.rs:2:fn needle() {}\nsrc/c.txt:1:needle"
    );
    assert_eq!(
        grep(json!({"pattern": "NEEDLE", "ignore_case": true, "glob": "*.rs", "files_only": true})).await,
        "src/a.rs\nsrc/deep/b.rs"
    );
    assert_eq!(
        grep(json!({"pattern": "needle", "path": "src/a.rs", "context": 1})).await,
        "src/a.rs-1-one\nsrc/a.rs:2:fn needle() {}\nsrc/a.rs-3-three"
    );
    assert_eq!(grep(json!({"pattern": "needle", "path": ".env"})).await, "Nothing matches.");
    assert_eq!(glob(json!({"pattern": "*.rs"})).await, ["src/a.rs", "src/deep/b.rs"]);
    assert_eq!(glob(json!({"pattern": "src/*.{rs,txt}"})).await, ["src/a.rs", "src/c.txt"]);
    assert_eq!(glob(json!({"pattern": ".env*"})).await, ["No files match."]);
    let invalid = Grep::new(guard(&folder)).actions(&json!({"pattern": "("}), &context);
    assert!(invalid.unwrap_err().0.contains("not valid"));
}
