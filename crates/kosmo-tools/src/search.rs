//! Finding files and text. Both skip what git ignores and files with secrets.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use async_trait::async_trait;
use globset::{GlobBuilder, GlobMatcher};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkMatch};
use ignore::WalkBuilder;
use kosmo_agent::{Action, Tool, ToolContext, ToolError, ToolOutput, parse_arguments};
use kosmo_guard::Guard;
use kosmo_llm::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::blocking;

const MAX_FILES: usize = 200;
const MAX_LINES: usize = 300;
const MAX_LINES_PER_FILE: usize = 50;
const MAX_LINE: usize = 400;
const MAX_CONTEXT: usize = 20;

/// Finds files by name.
pub struct Glob {
    guard: Guard,
}

impl Glob {
    pub fn new(guard: Guard) -> Self {
        Self { guard }
    }
}

#[derive(Deserialize)]
struct GlobArguments {
    pattern: String,
    path: Option<String>,
}

#[async_trait]
impl Tool for Glob {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "glob".to_owned(),
            description: format!(
                "Finds files by name, for example `**/*.rs` or `src/**/test_*.{{js,ts}}`. A pattern without a slash \
                 matches in every folder. Returns up to {MAX_FILES} paths, the most recently changed first. Skips \
                 files that git ignores."
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "The pattern"},
                    "path": {"type": "string", "description": "The folder to look in; the working folder by default"},
                },
                "required": ["pattern"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let GlobArguments { pattern, path } = parse_arguments(arguments)?;
        matcher(&pattern)?;
        Ok(vec![Action::Read { path: folder(path.as_deref(), context) }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let GlobArguments { pattern, path } = parse_arguments(&arguments)?;
        let matcher = matcher(&pattern)?;
        let folder = folder(path.as_deref(), context);
        let (working, guard) = (context.directory.clone(), self.guard.clone());
        let stop = StopOnDrop::default();
        let stopped = stop.0.clone();
        blocking(move || {
            let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
            for path in walk(&folder, &guard, &stopped)? {
                if matcher.is_match(path.strip_prefix(&folder).unwrap_or(&path)) {
                    let modified = path.metadata().and_then(|metadata| metadata.modified());
                    found.push((modified.unwrap_or(SystemTime::UNIX_EPOCH), path));
                }
            }
            if found.is_empty() {
                return Ok("No files match.".into());
            }
            found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            let mut lines: Vec<String> = found.iter().take(MAX_FILES).map(|(_, path)| shown(path, &working)).collect();
            if found.len() > MAX_FILES {
                lines.push(format!("[{} more files are not shown. Use a narrower pattern.]", found.len() - MAX_FILES));
            }
            Ok(lines.join("\n").into())
        })
        .await
    }
}

/// Searches the content of files.
pub struct Grep {
    guard: Guard,
}

impl Grep {
    pub fn new(guard: Guard) -> Self {
        Self { guard }
    }
}

#[derive(Deserialize)]
struct GrepArguments {
    pattern: String,
    path: Option<String>,
    glob: Option<String>,
    #[serde(default)]
    ignore_case: bool,
    #[serde(default)]
    files_only: bool,
    #[serde(default)]
    context: usize,
}

#[async_trait]
impl Tool for Grep {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "grep".to_owned(),
            description: format!(
                "Searches the content of files with a regular expression (Rust syntax, like ripgrep) and returns \
                 `path:line:text`, up to {MAX_LINES_PER_FILE} matches per file and {MAX_LINES} lines in total. Skips \
                 binary files and files that git ignores."
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "The regular expression"},
                    "path": {"type": "string", "description": "File or folder to search; the working folder by default"},
                    "glob": {"type": "string", "description": "Only files whose name matches, such as `*.php`"},
                    "ignore_case": {"type": "boolean"},
                    "files_only": {"type": "boolean", "description": "Return only the names of files with a match"},
                    "context": {
                        "type": "integer", "minimum": 0, "maximum": MAX_CONTEXT,
                        "description": "Lines to show before and after each match",
                    },
                },
                "required": ["pattern"],
                "additionalProperties": false,
            }),
        }
    }

    fn actions(&self, arguments: &Value, context: &ToolContext) -> Result<Vec<Action>, ToolError> {
        let arguments: GrepArguments = parse_arguments(arguments)?;
        expression(&arguments)?;
        arguments.glob.as_deref().map(matcher).transpose()?;
        Ok(vec![Action::Read { path: folder(arguments.path.as_deref(), context) }])
    }

    async fn run(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput, ToolError> {
        let arguments: GrepArguments = parse_arguments(&arguments)?;
        let folder = folder(arguments.path.as_deref(), context);
        let (working, guard) = (context.directory.clone(), self.guard.clone());
        let stop = StopOnDrop::default();
        let stopped = stop.0.clone();
        blocking(move || grep(&arguments, &folder, &working, &guard, &stopped)).await
    }
}

fn grep(
    arguments: &GrepArguments,
    folder: &Path,
    working: &Path,
    guard: &Guard,
    stopped: &AtomicBool,
) -> Result<ToolOutput, ToolError> {
    let expression = expression(arguments)?;
    let names = arguments.glob.as_deref().map(matcher).transpose()?;
    let context = if arguments.files_only { 0 } else { arguments.context.min(MAX_CONTEXT) };
    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(b'\0'))
        .line_number(true)
        .before_context(context)
        .after_context(context)
        .build();
    let limit = if arguments.files_only { MAX_FILES } else { MAX_LINES };
    let mut lines: Vec<String> = Vec::new();
    let mut full = false;
    for path in walk(folder, guard, stopped)? {
        if names.as_ref().is_some_and(|names| !names.is_match(path.strip_prefix(folder).unwrap_or(&path))) {
            continue;
        }
        if lines.len() >= limit {
            full = true;
            break;
        }
        let name = shown(&path, working);
        let mut found = Found {
            name: &name,
            lines: Vec::new(),
            matches: 0,
            most: if arguments.files_only { 1 } else { MAX_LINES_PER_FILE },
            stopped,
        };
        // Files that can't be read are skipped, as with other search tools.
        if searcher.search_path(&expression, &path, &mut found).is_err() || found.matches == 0 {
            continue;
        }
        if arguments.files_only {
            lines.push(name);
        } else {
            if found.matches > found.most {
                found.lines.push(format!("[{name} has more matches.]"));
            }
            lines.append(&mut found.lines);
        }
    }
    if lines.is_empty() {
        return Ok("Nothing matches.".into());
    }
    if full || lines.len() > limit {
        lines.truncate(limit);
        lines.push("[There are more results. Use a narrower pattern, path or glob.]".to_owned());
    }
    Ok(lines.join("\n").into())
}

fn expression(arguments: &GrepArguments) -> Result<grep_regex::RegexMatcher, ToolError> {
    if arguments.pattern.is_empty() {
        return Err("The pattern is empty.".into());
    }
    RegexMatcherBuilder::new()
        .case_insensitive(arguments.ignore_case)
        .line_terminator(Some(b'\n'))
        .build(&arguments.pattern)
        .map_err(|error| ToolError(format!("The pattern is not valid: {error}")))
}

fn matcher(pattern: &str) -> Result<GlobMatcher, ToolError> {
    let pattern = pattern.trim_start_matches("./");
    // Like in `.gitignore`: a plain name matches in every folder.
    let everywhere = if pattern.contains('/') { pattern.to_owned() } else { format!("**/{pattern}") };
    GlobBuilder::new(&everywhere)
        .literal_separator(true)
        .build()
        .map(|glob| glob.compile_matcher())
        .map_err(|error| ToolError(format!("The pattern is not valid: {error}.")))
}

fn folder(path: Option<&str>, context: &ToolContext) -> PathBuf {
    context.resolve(path.filter(|path| !path.is_empty()).unwrap_or("."))
}

fn shown(path: &Path, working: &Path) -> String {
    path.strip_prefix(working).unwrap_or(path).display().to_string()
}

/// All files in a folder that a search may look at, in order.
fn walk<'a>(
    folder: &Path,
    guard: &'a Guard,
    stopped: &'a AtomicBool,
) -> Result<impl Iterator<Item = PathBuf> + use<'a>, ToolError> {
    if !folder.exists() {
        return Err(ToolError(format!("{} does not exist.", folder.display())));
    }
    let hidden = guard.clone();
    let files = WalkBuilder::new(folder)
        // Hidden files such as `.github` matter; the repository's data doesn't.
        .hidden(false)
        .require_git(false)
        .filter_entry(move |entry| entry.file_name() != ".git" && !hidden.is_secret(entry.path()))
        .sort_by_file_path(Path::cmp)
        .build();
    Ok(files
        .take_while(|_| !stopped.load(Ordering::Relaxed))
        .filter_map(Result::ok)
        // The start itself is not filtered above.
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()) && !guard.is_secret(entry.path()))
        .map(ignore::DirEntry::into_path))
}

/// Ends the search when the call is cancelled.
#[derive(Default)]
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Found<'a> {
    name: &'a str,
    lines: Vec<String>,
    matches: usize,
    most: usize,
    stopped: &'a AtomicBool,
}

impl Found<'_> {
    fn add(&mut self, number: Option<u64>, mark: char, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches(['\n', '\r']);
        let cut = text.floor_char_boundary(MAX_LINE);
        let more = if cut < text.len() { " [line cut]" } else { "" };
        self.lines.push(format!("{}{mark}{}{mark}{}{more}", self.name, number.unwrap_or(0), &text[..cut]));
    }
}

impl Sink for Found<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, found: &SinkMatch<'_>) -> io::Result<bool> {
        self.matches += 1;
        if self.matches > self.most {
            return Ok(false);
        }
        self.add(found.line_number(), ':', found.bytes());
        Ok(!self.stopped.load(Ordering::Relaxed))
    }

    fn context(&mut self, _: &Searcher, context: &SinkContext<'_>) -> io::Result<bool> {
        self.add(context.line_number(), '-', context.bytes());
        Ok(true)
    }

    fn context_break(&mut self, _: &Searcher) -> io::Result<bool> {
        self.lines.push("--".to_owned());
        Ok(true)
    }
}
