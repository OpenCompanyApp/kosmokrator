use async_trait::async_trait;
use kosmo_agent::{Action, Tool, ToolContext, ToolError, ToolOutput, parse_arguments};
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    blocking,
    files::{self, Seen, SeenFiles},
};

/// Creates a file or replaces all of it.
pub struct FileWrite {
    seen: SeenFiles,
}

impl FileWrite {
    pub fn new(seen: SeenFiles) -> Self {
        Self { seen }
    }
}

#[derive(Deserialize)]
struct Arguments {
    path: String,
    content: String,
}

#[async_trait]
impl Tool for FileWrite {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "file_write".to_owned(),
            description: "Creates a file with the given content, and the folders it needs. An existing file is \
                          replaced completely, so read it first. To change a part of a file, use file_edit."
                .to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "The file, absolute or relative to the working folder"},
                    "content": {"type": "string", "description": "The complete new content"},
                },
                "required": ["path", "content"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let Arguments { path, .. } = parse_arguments(arguments)?;
        if path.is_empty() {
            return Err("The path is empty.".into());
        }
        Ok(vec![Action::Write { path: context.resolve(&path) }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let Arguments { path: shown, content } = parse_arguments(&arguments)?;
        let path = context.resolve(&shown);
        let seen = self.seen.clone();
        blocking(move || {
            if path.is_dir() {
                return Err(ToolError(format!("{shown} is a folder.")));
            }
            let old = path.exists().then(|| files::read_text(&path, &shown));
            // An empty file has nothing to lose.
            if old.as_ref().is_some_and(|old| old.as_deref() != Ok("")) {
                match seen.check(&path) {
                    Seen::AsItIs => {}
                    Seen::Never => {
                        return Err(ToolError(format!(
                            "{shown} already exists and you haven't read it. Read it first, or use another name."
                        )));
                    }
                    Seen::Before => {
                        return Err(ToolError(format!("{shown} has changed since you read it. Read it again first.")));
                    }
                }
            }
            files::write(&path, &content).map_err(|error| ToolError(format!("Can't write {shown}: {error}.")))?;
            seen.remember(&path);
            let old = old.map(Result::unwrap_or_default);
            let change = files::change(&path, old.as_deref(), Some(&content));
            let verb = if old.is_some() { "Replaced" } else { "Created" };
            let text = format!("{verb} {shown} ({}).", files::counts(&change));
            Ok(ToolOutput { text, changes: vec![change], ..Default::default() })
        })
        .await
    }
}
