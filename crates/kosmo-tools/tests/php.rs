//! Compares the tools with recordings of the PHP version, so that every
//! difference is one we chose. `php/record.php` makes the recordings.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use kosmo_agent::{AgentId, Tool, ToolContext, ToolError};
use kosmo_guard::{Guard, GuardOptions, Rules};
use kosmo_tools::{ApplyPatch, FileEdit, FileWrite, Glob, Grep, SeenFiles};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Cases {
    tools: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    tool: String,
    files: BTreeMap<String, String>,
    arguments: Value,
}

#[derive(Deserialize)]
struct Recorded {
    tools: Vec<Record>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct Record {
    name: String,
    ok: bool,
    files: Option<BTreeMap<String, String>>,
    found: Option<Vec<String>>,
}

/// What the Rust version does differently on purpose.
const DIFFERENT: [&str; 6] = [
    // New files always end with a line break.
    "patch adds",
    "patch adds with a final line break",
    "patch changes several files",
    // A patch is applied completely or not at all.
    "patch that half fits",
    // A pattern without a folder finds files in all of them, and names are
    // relative to the working folder, so that other tools can use them.
    "glob in one folder",
    "glob with a path",
];

fn guard(project: PathBuf) -> Guard {
    Guard::new(GuardOptions {
        home: Some(project.join("../home")),
        data: project.join("../home/.kosmo"),
        project,
        rules: Rules::default(),
        sandbox: None,
        read_only: false,
    })
}

fn files(folder: &Path, root: &Path, found: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, root, found);
        } else {
            let name = path.strip_prefix(root).unwrap().to_str().unwrap().to_owned();
            found.insert(name, fs::read_to_string(path).unwrap());
        }
    }
}

async fn run(name: &str, case: Case) -> Record {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    for (name, content) in &case.files {
        fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
        fs::write(root.join(name), content).unwrap();
    }
    let seen = SeenFiles::default();
    let tool: Box<dyn Tool> = match case.tool.as_str() {
        "apply_patch" => Box::new(ApplyPatch::new(seen)),
        "file_edit" => Box::new(FileEdit::new(seen)),
        "file_write" => Box::new(FileWrite::new(seen)),
        "glob" => Box::new(Glob::new(guard(root.clone()))),
        "grep" => Box::new(Grep::new(guard(root.clone()))),
        other => panic!("{other}"),
    };
    let context = ToolContext::new(AgentId::main(), root.clone());
    let result = match tool.actions(&case.arguments, &context) {
        Ok(_) => tool.run(case.arguments.clone(), &context).await.map(|output| output.text),
        Err(error) => Err(error),
    };
    let ok = result.is_ok();
    let searching = matches!(case.tool.as_str(), "glob" | "grep");
    let found = searching.then(|| {
        let text = result.unwrap_or_else(|ToolError(error)| error);
        let mut lines: Vec<String> = text
            .lines()
            .filter(|line| !matches!(*line, "No files match." | "Nothing matches."))
            .map(str::to_owned)
            .collect();
        lines.sort();
        lines
    });
    let files = (!searching).then(|| {
        let mut all = BTreeMap::new();
        files(&root, &root, &mut all);
        all
    });
    Record { name: name.to_owned(), ok, files, found }
}

#[tokio::test]
async fn tools_do_what_they_did() {
    let cases: Cases = serde_json::from_str(include_str!("php/cases.json")).unwrap();
    let recorded: Recorded = serde_json::from_str(include_str!("php/recorded.json")).unwrap();
    assert_eq!(cases.tools.len(), recorded.tools.len());
    let mut wrong = Vec::new();
    for (case, record) in cases.tools.into_iter().zip(recorded.tools) {
        let now = run(&record.name, case).await;
        if (now == record) == DIFFERENT.contains(&record.name.as_str()) {
            wrong.push(format!("{now:?}\n  before: {record:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
