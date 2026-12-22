use std::{
    fs,
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use kosmo_agent::{Action, ChangeKind, FileChange, Tool, ToolContext, ToolError, ToolOutput, parse_arguments};
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    blocking,
    files::{self, SeenFiles},
};

/// Changes several files at once, all of them or none.
pub struct ApplyPatch {
    seen: SeenFiles,
}

impl ApplyPatch {
    pub fn new(seen: SeenFiles) -> Self {
        Self { seen }
    }
}

const DESCRIPTION: &str = "Changes several places or files in one step; nothing is changed when any part doesn't fit. \
For a single change file_edit is simpler. The format:

*** Begin Patch
*** Update File: src/a.rs
@@ fn main() {
 unchanged line
-removed line
+added line
*** Add File: src/new.rs
+first line
*** Delete File: src/old.rs
*** End Patch

Every line of an update starts with a space, `-` or `+`. Start each change with `@@`. Give about three unchanged lines \
around it; when they occur more than once, put a line that comes before them, such as the function's first line, \
behind `@@`. `*** Move to: path` after an Update line also renames the file.";

#[derive(Deserialize)]
struct Arguments {
    patch: String,
}

#[async_trait]
impl Tool for ApplyPatch {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "apply_patch".to_owned(),
            description: DESCRIPTION.to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {"patch": {"type": "string", "description": "The whole patch"}},
                "required": ["patch"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let Arguments { patch } = parse_arguments(arguments)?;
        let mut actions = Vec::new();
        for section in parse(&patch)? {
            let moved = if let Section::Update { to, .. } = &section { to.clone() } else { None };
            for path in [Some(section.path().to_owned()), moved].into_iter().flatten() {
                let action = Action::Write { path: context.resolve(&path) };
                if !actions.contains(&action) {
                    actions.push(action);
                }
            }
        }
        Ok(actions)
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let Arguments { patch } = parse_arguments(&arguments)?;
        let sections = parse(&patch)?;
        let mut plan = Plan::default();
        let resolve = |path: &str| context.resolve(path);
        let files: Vec<(PathBuf, Option<PathBuf>)> = sections
            .iter()
            .map(|section| {
                let to = if let Section::Update { to: Some(to), .. } = section { Some(resolve(to)) } else { None };
                (resolve(section.path()), to)
            })
            .collect();
        let seen = self.seen.clone();
        blocking(move || {
            for (section, (path, to)) in sections.iter().zip(files) {
                plan.add(section, path, to)?;
            }
            plan.carry_out(&seen)
        })
        .await
    }
}

#[derive(Debug, PartialEq)]
enum Section {
    Add { path: String, content: String },
    Delete { path: String },
    Update { path: String, to: Option<String>, hunks: Vec<Hunk> },
}

impl Section {
    fn path(&self) -> &str {
        match self {
            Self::Add { path, .. } | Self::Delete { path } | Self::Update { path, .. } => path,
        }
    }
}

#[derive(Debug, Default, PartialEq)]
struct Hunk {
    /// A line that comes before the change.
    header: Option<String>,
    lines: Vec<(Kind, String)>,
    at_end: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Same,
    Removed,
    Added,
}

fn parse(patch: &str) -> Result<Vec<Section>, ToolError> {
    let mut lines = patch.trim().lines().peekable();
    // Some models wrap the patch in a shell heredoc or a code fence.
    while let Some(line) = lines.peek()
        && line.trim() != "*** Begin Patch"
    {
        lines.next();
    }
    if lines.next().is_none() {
        return Err("The patch has to start with `*** Begin Patch`.".into());
    }
    let mut sections = Vec::new();
    let mut complete = false;
    while let Some(line) = lines.next() {
        if line.trim() == "*** End Patch" {
            complete = true;
            break;
        }
        let path = |prefix: &str| line.strip_prefix(prefix).map(|path| path.trim().to_owned());
        if let Some(path) = path("*** Add File:") {
            let mut content = String::new();
            while let Some(line) = lines.next_if(|line| !line.starts_with("*** ")) {
                let text = line.strip_prefix('+').ok_or_else(|| unexpected(line, "Every line of a new file starts"))?;
                content.push_str(text);
                content.push('\n');
            }
            sections.push(Section::Add { path, content });
        } else if let Some(path) = path("*** Delete File:") {
            sections.push(Section::Delete { path });
        } else if let Some(path) = path("*** Update File:") {
            let to = lines
                .next_if(|line| line.starts_with("*** Move to:"))
                .map(|line| line["*** Move to:".len()..].trim().to_owned());
            let mut hunks: Vec<Hunk> = Vec::new();
            while let Some(line) = lines.next_if(|line| !line.starts_with("*** ") || line.trim() == "*** End of File") {
                if line.trim() == "*** End of File" {
                    hunks.last_mut().ok_or("`*** End of File` belongs after a change.")?.at_end = true;
                } else if let Some(header) = line.strip_prefix("@@") {
                    // Also accepts `@@ -1,2 +1,2 @@ fn main()`; the numbers are often wrong.
                    let header = header.trim();
                    let header = match header.strip_prefix('-').and_then(|rest| rest.split_once("@@")) {
                        Some((_, rest)) => rest.trim(),
                        None => header.trim_end_matches("@@").trim(),
                    };
                    let header = (!header.is_empty()).then(|| header.to_owned());
                    hunks.push(Hunk { header, ..Hunk::default() });
                } else {
                    if hunks.is_empty() {
                        hunks.push(Hunk::default());
                    }
                    let (kind, text) = match line.as_bytes().first() {
                        // Some models leave empty context lines completely empty.
                        None => (Kind::Same, ""),
                        Some(b' ') => (Kind::Same, &line[1..]),
                        Some(b'-') => (Kind::Removed, &line[1..]),
                        Some(b'+') => (Kind::Added, &line[1..]),
                        _ => return Err(unexpected(line, "Lines of an update start with a space, `-`")),
                    };
                    hunks.last_mut().expect("one was just added").lines.push((kind, text.to_owned()));
                }
            }
            // Two headers in a row narrow the place down step by step; the last one says enough.
            hunks.retain(|hunk| !hunk.lines.is_empty());
            if hunks.is_empty() && to.is_none() {
                return Err(ToolError(format!("The update of {path} contains no changes.")));
            }
            sections.push(Section::Update { path, to, hunks });
        } else if !line.trim().is_empty() {
            return Err(ToolError(format!("Expected a file header such as `*** Update File: path`, but got: {line}")));
        }
    }
    if !complete {
        return Err("The patch has no `*** End Patch`; it may have been cut off.".into());
    }
    if sections.is_empty() {
        return Err("The patch is empty.".into());
    }
    if let Some(section) = sections.iter().find(|section| section.path().is_empty()) {
        return Err(ToolError(format!("A file header has no path: {section:?}")));
    }
    Ok(sections)
}

fn unexpected(line: &str, rule: &str) -> ToolError {
    ToolError(format!("{rule} or `+`, but this one doesn't: {line}"))
}

/// Everything a patch does, worked out before the first file is touched.
#[derive(Default)]
struct Plan {
    files: Vec<Planned>,
}

struct Planned {
    path: PathBuf,
    shown: String,
    /// What is there now.
    old: Option<String>,
    new: Option<String>,
    from: Option<(PathBuf, String)>,
}

impl Plan {
    fn add(&mut self, section: &Section, path: PathBuf, to: Option<PathBuf>) -> Result<(), ToolError> {
        let shown = section.path().to_owned();
        // An earlier part of the patch may have changed the same file.
        let known = self.files.iter().position(|file| file.path == path);
        let exists = known.map_or_else(|| path.exists(), |index| self.files[index].new.is_some());
        let index = match known {
            Some(index) => index,
            None => {
                let old = if exists { Some(files::read_text(&path, &shown)?) } else { None };
                self.files.push(Planned { path, shown: shown.clone(), new: old.clone(), old, from: None });
                self.files.len() - 1
            }
        };
        let missing = || ToolError(format!("{shown} does not exist."));
        match section {
            Section::Add { .. } if exists => {
                return Err(ToolError(format!("{shown} already exists. Use `*** Update File:` to change it.")));
            }
            Section::Add { content, .. } => self.files[index].new = Some(content.clone()),
            Section::Delete { .. } if !exists => return Err(missing()),
            Section::Delete { .. } => self.files[index].new = None,
            Section::Update { hunks, .. } => {
                let text = self.files[index].new.take().ok_or_else(missing)?;
                let new = apply(&text, hunks, &shown)?;
                let Some(to) = to.filter(|to| *to != self.files[index].path) else {
                    self.files[index].new = Some(new);
                    return Ok(());
                };
                if to.exists() || self.files.iter().any(|file| file.path == to) {
                    return Err(ToolError(format!("{} already exists.", to.display())));
                }
                let from = Some((self.files[index].path.clone(), text));
                let shown = format!("{shown} → {}", to.display());
                self.files.push(Planned { path: to, shown, old: None, new: Some(new), from });
            }
        }
        Ok(())
    }

    fn carry_out(self, seen: &SeenFiles) -> Result<ToolOutput, ToolError> {
        // New places first: nothing is deleted before its copy is written.
        let (writes, deletes): (Vec<&Planned>, Vec<&Planned>) = self.files.iter().partition(|file| file.new.is_some());
        let mut done: Vec<&Planned> = Vec::new();
        for file in writes.into_iter().chain(deletes) {
            let result = match &file.new {
                Some(content) => files::write(&file.path, content).and_then(|()| match &file.from {
                    Some((from, _)) => copy_mode(from, &file.path),
                    None => Ok(()),
                }),
                None if file.old.is_some() => fs::remove_file(&file.path),
                None => Ok(()),
            };
            if let Err(error) = result {
                let mut problem = format!("Can't change {}: {error}.", file.shown);
                for file in done.iter().rev() {
                    let undone = match &file.old {
                        Some(old) => files::write(&file.path, old),
                        None => fs::remove_file(&file.path),
                    };
                    if undone.is_err() {
                        problem.push_str(&format!(" {} could not be restored.", file.shown));
                    }
                }
                problem.push_str(" The other files are as they were.");
                return Err(ToolError(problem));
            }
            done.push(file);
        }

        let mut text = String::new();
        let mut changes: Vec<FileChange> = Vec::new();
        for file in &self.files {
            if file.new.is_some() {
                seen.remember(&file.path);
            }
            // The other half of a move, or a file that came and went.
            let moved_away =
                self.files.iter().any(|other| other.from.as_ref().is_some_and(|(from, _)| *from == file.path));
            if moved_away || (file.old.is_none() && file.new.is_none()) {
                continue;
            }
            let change = match &file.from {
                Some((from, old)) => FileChange {
                    kind: ChangeKind::MovedTo(file.path.clone()),
                    ..files::change(from, Some(old), file.new.as_deref())
                },
                None => files::change(&file.path, file.old.as_deref(), file.new.as_deref()),
            };
            let verb = match change.kind {
                ChangeKind::Created => "Created",
                ChangeKind::Changed => "Changed",
                ChangeKind::Deleted => "Deleted",
                ChangeKind::MovedTo(_) => "Moved",
            };
            text.push_str(&format!("{verb} {} ({}).\n", file.shown, files::counts(&change)));
            changes.push(change);
        }
        Ok(ToolOutput { text: text.trim_end().to_owned(), changes, ..Default::default() })
    }
}

fn copy_mode(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::set_permissions(to, from.metadata()?.permissions())
}

fn apply(text: &str, hunks: &[Hunk], shown: &str) -> Result<String, ToolError> {
    let windows = text.contains("\r\n");
    let ends_with_break = text.is_empty() || text.ends_with('\n');
    let lines: Vec<&str> = text.lines().collect();
    let mut result: Vec<&str> = Vec::new();
    // Everything before this line is already in the result.
    let mut position = 0;
    for hunk in hunks {
        let mut from = position;
        if let Some(header) = &hunk.header {
            let place = lines[from..]
                .iter()
                .position(|line| line.trim() == header)
                .or_else(|| lines[from..].iter().position(|line| line.contains(&**header)));
            let place = place.ok_or_else(|| {
                ToolError(format!("{shown} has no line `{header}` after line {from}. Read the file again."))
            })?;
            from += place;
        }
        let old: Vec<&str> =
            hunk.lines.iter().filter(|(kind, _)| *kind != Kind::Added).map(|(_, text)| &**text).collect();
        let start = if old.is_empty() {
            // Only additions: after the header, or at the end.
            if hunk.header.is_some() && !hunk.at_end { from + 1 } else { lines.len() }
        } else {
            find(&lines, from, &old, hunk, shown)?
        };
        result.extend(&lines[position..start]);
        position = start;
        for (kind, text) in &hunk.lines {
            match kind {
                // The file's own line, whose white space may differ.
                Kind::Same => {
                    result.push(lines[position]);
                    position += 1;
                }
                Kind::Removed => position += 1,
                Kind::Added => result.push(text),
            }
        }
    }
    result.extend(&lines[position..]);
    let line_break = if windows { "\r\n" } else { "\n" };
    let mut new = result.join(line_break);
    if ends_with_break && !new.is_empty() {
        new.push_str(line_break);
    }
    Ok(new)
}

fn find(lines: &[&str], from: usize, old: &[&str], hunk: &Hunk, shown: &str) -> Result<usize, ToolError> {
    let places = |same: fn(&str, &str) -> bool| -> Vec<usize> {
        (from..(lines.len() + 1).saturating_sub(old.len()))
            .filter(|start| !hunk.at_end || start + old.len() == lines.len())
            .filter(|start| lines[*start..].iter().zip(old).all(|(line, old)| same(line, old)))
            .collect()
    };
    let mut found = places(|a, b| a == b);
    if found.is_empty() {
        found = places(|a, b| a.trim_end() == b.trim_end());
    }
    match found[..] {
        [] => Err(ToolError(format!(
            "These lines are not in {shown} after line {from}. Read the file again.\n{}",
            old.join("\n")
        ))),
        [first, ..] if found.len() == 1 || hunk.header.is_some() => Ok(first),
        _ => Err(ToolError(format!(
            "These lines are in {shown} at {} places. Add more lines, or a line that comes before them behind `@@`.\n{}",
            found.len(),
            old.join("\n")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use kosmo_agent::AgentId;

    use super::*;

    struct Project(tempfile::TempDir);

    impl Project {
        fn new(files: &[(&str, &str)]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            for (name, content) in files {
                fs::write(folder.path().join(name), content).unwrap();
            }
            Self(folder)
        }

        async fn patch(&self, body: &str) -> Result<ToolOutput, String> {
            let context = ToolContext::new(AgentId::main(), self.0.path().to_owned());
            let arguments = json!({"patch": format!("*** Begin Patch\n{body}\n*** End Patch")});
            let tool = ApplyPatch::new(SeenFiles::default());
            tool.actions(&arguments, &context).map_err(|error| error.0)?;
            tool.run(arguments, &context).await.map_err(|error| error.0)
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.0.path().join(name)).unwrap_or_else(|_| "(missing)".to_owned())
        }
    }

    #[tokio::test]
    async fn changes_adds_moves_and_deletes() {
        let project = Project::new(&[("a", "1\n2\n3\n4\n5\n"), ("b", "x\r\ny"), ("c", "gone\n")]);
        let output = project
            .patch(
                "*** Update File: a\n@@\n 1\n-2\n+two\n 3\n@@\n 4\n+4.5\n 5\n*** Update File: b\n*** Move to: sub/d\n\
                 @@\n-x\n+z\n*** Delete File: c\n*** Add File: e\n+new",
            )
            .await
            .unwrap();
        assert_eq!(project.read("a"), "1\ntwo\n3\n4\n4.5\n5\n");
        assert_eq!(project.read("sub/d"), "z\r\ny");
        assert_eq!((project.read("b"), project.read("c")), ("(missing)".into(), "(missing)".into()));
        assert_eq!(project.read("e"), "new\n");
        assert_eq!(output.changes.len(), 4, "{}", output.text);
        assert!(output.text.contains("Moved b →") && output.text.contains("Deleted c (+0 −1"), "{}", output.text);
    }

    #[tokio::test]
    async fn needs_a_certain_place() {
        let text = "fn a() {\n    x();\n}\nfn b() {\n    x();\n}\n";
        let project = Project::new(&[("f", text)]);
        let error = project.patch("*** Update File: f\n@@\n-    x();\n+    y();").await.unwrap_err();
        assert!(error.contains("2 places"), "{error}");
        project.patch("*** Update File: f\n@@ fn b() {\n-    x();\n+    y();").await.unwrap();
        assert_eq!(project.read("f"), "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n");
        project.patch("*** Update File: f\n@@ fn a() {\n+    first();").await.unwrap();
        assert!(project.read("f").starts_with("fn a() {\n    first();\n    x();"));
    }

    #[tokio::test]
    async fn changes_nothing_when_a_part_does_not_fit() {
        let project = Project::new(&[("a", "1\n"), ("b", "2\n")]);
        let error =
            project.patch("*** Update File: a\n@@\n-1\n+one\n*** Update File: b\n@@\n-3\n+x").await.unwrap_err();
        assert!(error.contains("not in b"), "{error}");
        assert_eq!(project.read("a"), "1\n");
        assert!(project.patch("*** Add File: a\n+x").await.unwrap_err().contains("already exists"));
        assert!(project.patch("*** Update File: a\n?").await.unwrap_err().contains("doesn't"));
        // A folder stands in the way of the second file.
        fs::create_dir(project.0.path().join("dir")).unwrap();
        let error = project.patch("*** Update File: a\n@@\n-1\n+one\n*** Add File: b/x\n+x").await.unwrap_err();
        assert!(error.contains("as they were"), "{error}");
        assert_eq!(project.read("a"), "1\n");
    }
}
