use async_trait::async_trait;
use kosmo_agent::{Action, Tool, ToolContext, ToolError, ToolOutput, parse_arguments};
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    blocking,
    files::{self, SeenFiles},
};

/// Replaces one piece of text in a file.
pub struct FileEdit {
    seen: SeenFiles,
}

impl FileEdit {
    pub fn new(seen: SeenFiles) -> Self {
        Self { seen }
    }
}

#[derive(Deserialize)]
struct Arguments {
    path: String,
    old_string: String,
    new_string: String,
    #[serde(default)]
    replace_all: bool,
}

#[async_trait]
impl Tool for FileEdit {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "file_edit".to_owned(),
            description: "Replaces text in a file. old_string has to be exactly what is in the file, including \
                          spaces and line breaks, and may occur only once unless you set replace_all. Take just \
                          enough of the lines around the change to make it unique."
                .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "The file, absolute or relative to the working folder"},
                    "old_string": {"type": "string", "description": "The text to replace"},
                    "new_string": {"type": "string", "description": "The text to put in its place"},
                    "replace_all": {"type": "boolean", "description": "Replace every occurrence"},
                },
                "required": ["path", "old_string", "new_string"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let Arguments { path, old_string, new_string, .. } = parse_arguments(arguments)?;
        if path.is_empty() {
            return Err("The path is empty.".into());
        }
        if old_string.is_empty() {
            return Err("old_string is empty. Use file_write to create a file.".into());
        }
        if old_string == new_string {
            return Err("old_string and new_string are the same.".into());
        }
        Ok(vec![Action::Write { path: context.resolve(&path) }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let Arguments { path: shown, old_string, new_string, replace_all } = parse_arguments(&arguments)?;
        let path = context.resolve(&shown);
        let seen = self.seen.clone();
        blocking(move || {
            let old = files::read_text(&path, &shown)?;
            let new = replace(&old, &old_string, &new_string, replace_all, &shown)?;
            files::write(&path, &new).map_err(|error| ToolError(format!("Can't write {shown}: {error}.")))?;
            seen.remember(&path);
            let change = files::change(&path, Some(&old), Some(&new));
            let text = format!("Changed {shown} ({}).", files::counts(&change));
            Ok(ToolOutput { text, changes: vec![change], ..Default::default() })
        })
        .await
    }
}

fn replace(text: &str, old: &str, new: &str, all: bool, shown: &str) -> Result<String, ToolError> {
    // The model sees and writes plain line breaks, also for Windows files.
    let windows = |piece: &str| piece.replace("\r\n", "\n").replace('\n', "\r\n");
    let (old, new) = match text.matches(old).count() {
        0 if text.contains("\r\n") => (windows(old), windows(new)),
        _ => (old.to_owned(), new.to_owned()),
    };
    match text.matches(&old).count() {
        0 => Err(ToolError(not_found(text, &old, shown))),
        count if count > 1 && !all => Err(ToolError(format!(
            "old_string occurs {count} times in {shown}. Add more of the lines around it, or set replace_all."
        ))),
        _ => Ok(text.replace(&old, &new)),
    }
}

/// Says what is different when the text is there with other white space.
fn not_found(text: &str, old: &str, shown: &str) -> String {
    let squash = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
    let wanted: Vec<String> = old.trim().lines().map(squash).collect();
    let lines: Vec<&str> = text.lines().collect();
    let place = lines
        .windows(wanted.len().max(1))
        .position(|window| window.iter().zip(&wanted).all(|(line, wanted)| squash(line) == *wanted));
    match place {
        Some(start) => {
            let there = lines[start..start + wanted.len()].join("\n");
            format!(
                "old_string is not in {shown}, but line {} has the same text with other white space:\n{there}",
                start + 1
            )
        }
        None => format!("old_string is not in {shown}. Read the file again to see its current text."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_only_what_is_certain() {
        let edit = |text, old, new, all| replace(text, old, new, all, "f").map_err(|error| error.0);
        assert_eq!(edit("a b a", "b", "c", false).unwrap(), "a c a");
        assert_eq!(edit("a b a", "a", "c", true).unwrap(), "c b c");
        assert!(edit("a b a", "a", "c", false).unwrap_err().contains("2 times"));
        assert_eq!(edit("x\r\ny\r\n", "x\ny", "1\n2", false).unwrap(), "1\r\n2\r\n");
        let hint = edit("fn a() {\n\tb();\n}\n", "    b();", "c", false).unwrap_err();
        assert!(hint.contains("line 2") && hint.contains("\tb();"), "{hint}");
        assert!(edit("a", "zzz", "c", false).unwrap_err().contains("Read the file"));
    }
}
