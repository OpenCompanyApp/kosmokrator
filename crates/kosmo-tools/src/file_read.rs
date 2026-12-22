use std::{
    fmt::Write as _,
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

use async_trait::async_trait;
use kosmo_agent::{Action, Tool, ToolContext, ToolError, ToolOutput, parse_arguments};
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{SeenFiles, blocking};

const DEFAULT_LINES: usize = 2000;
const MAX_LINES: usize = 5000;
const MAX_LINE_BYTES: usize = 2000;
const MAX_OUTPUT_BYTES: usize = 100_000;

/// Reads text files, a part at a time when they are long.
pub struct FileRead {
    seen: SeenFiles,
}

impl FileRead {
    pub fn new(seen: SeenFiles) -> Self {
        Self { seen }
    }
}

#[derive(Deserialize)]
struct Arguments {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[async_trait]
impl Tool for FileRead {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "file_read".to_owned(),
            description: format!(
                "Reads a text file. Every line is returned as its number, a tab and its text; the number and tab are \
                 not part of the file. Returns up to {DEFAULT_LINES} lines; use offset and limit for other parts of a \
                 long file."
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "The file, absolute or relative to the working folder"},
                    "offset": {"type": "integer", "minimum": 1, "description": "First line to read, counted from 1"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LINES, "description": "Number of lines"},
                },
                "required": ["path"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let Arguments { path, .. } = parse_arguments(arguments)?;
        if path.is_empty() {
            return Err("The path is empty.".into());
        }
        Ok(vec![Action::Read { path: context.resolve(&path) }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let Arguments { path, offset, limit } = parse_arguments(&arguments)?;
        let file = context.resolve(&path);
        let first = offset.unwrap_or(1).max(1);
        let limit = limit.unwrap_or(DEFAULT_LINES).clamp(1, MAX_LINES);
        let seen = self.seen.clone();
        blocking(move || {
            // Before reading, so that a change in the meantime is noticed.
            seen.remember(&file);
            read(&file, &path, first, limit)
        })
        .await
    }
}

fn read(file: &Path, shown: &str, first: usize, limit: usize) -> Result<ToolOutput, ToolError> {
    let explain = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => ToolError(format!("{shown} does not exist.")),
        _ => ToolError(format!("Can't read {shown}: {error}.")),
    };
    // Checked before opening, because opening a named pipe waits for a writer.
    let kind = file.metadata().map_err(explain)?;
    if kind.is_dir() {
        return Err(ToolError(format!("{shown} is a folder.")));
    }
    if !kind.is_file() {
        return Err(ToolError(format!("{shown} is not a regular file.")));
    }
    let mut reader = BufReader::with_capacity(64 * 1024, File::open(file).map_err(explain)?);
    if reader.fill_buf().map_err(explain)?.contains(&0) {
        return Err(ToolError(format!("{shown} is a binary file.")));
    }

    let mut output = String::new();
    let mut number = 0;
    let mut line = Vec::new();
    // The line where reading stopped because the output was full.
    let mut stopped_at = None;
    while next_line(&mut reader, &mut line).map_err(explain)? {
        number += 1;
        if number < first || stopped_at.is_some() {
            continue;
        }
        if number >= first + limit || output.len() >= MAX_OUTPUT_BYTES {
            stopped_at = Some(number);
            continue;
        }
        let _ = writeln!(output, "{number}\t{}", text(&line));
    }

    if number == 0 {
        return Ok("(The file is empty.)".into());
    }
    if output.is_empty() {
        return Err(ToolError(format!("{shown} has only {number} lines.")));
    }
    if let Some(next) = stopped_at {
        let _ = write!(output, "[Lines {next} to {number} are not shown. Continue with offset {next}.]");
    } else {
        output.pop();
    }
    Ok(output.into())
}

/// Reads one line without its line ending, keeping only the start of very long
/// lines. Returns false at the end of the file.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    // One byte more than what is shown tells whether something was cut.
    let limit = MAX_LINE_BYTES as u64 + 1;
    if reader.by_ref().take(limit).read_until(b'\n', line)? == 0 {
        return Ok(false);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    } else {
        reader.skip_until(b'\n')?;
    }
    Ok(true)
}

fn text(line: &[u8]) -> String {
    if line.len() <= MAX_LINE_BYTES {
        return String::from_utf8_lossy(line).into_owned();
    }
    let mut end = MAX_LINE_BYTES;
    // Don't cut in the middle of a character.
    while end > 0 && line[end] & 0b1100_0000 == 0b1000_0000 {
        end -= 1;
    }
    format!("{} [line cut]", String::from_utf8_lossy(&line[..end]))
}
