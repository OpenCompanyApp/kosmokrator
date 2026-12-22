//! The system prompt. It is built once per conversation and then stays as it is,
//! so anything that changes later reaches the model as a message instead.

use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const BASE: &str = include_str!("../data/system.md");

/// Longer instruction files are cut, so one file can't fill the context.
const MAX_INSTRUCTIONS: usize = 64 * 1024;

/// Facts about the place an agent works in.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    pub directory: PathBuf,
    /// The user's KosmoKrator folder, usually `~/.kosmo`.
    pub user_folder: Option<PathBuf>,
    pub today: String,
    pub commands: Commands,
    /// What is known from earlier sessions, one per line.
    pub memories: String,
}

/// How shell commands are limited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Commands {
    /// By a sandbox around the project.
    #[default]
    Contained,
    /// There is no sandbox, so the user approves them.
    Approved,
    /// Nothing may be changed at all.
    ReadOnly,
}

impl Commands {
    fn explain(self) -> &'static str {
        match self {
            Self::Contained => {
                "You may change files in the project without asking. Shell commands run in a sandbox: they can write \
                 in the project and in temporary folders, and have no network. When a command needs more, set its \
                 `access` and give the `reason`; the user decides. Ask for access when you need it, not as a \
                 precaution, and only after considering whether the work can be done without it."
            }
            Self::Approved => {
                "You may change files in the project without asking. This system has no sandbox, so the user approves \
                 shell commands that do more than read. Prefer the dedicated tools, and explain in `reason` what a \
                 command is for when that is not obvious."
            }
            Self::ReadOnly => {
                "This session is read-only: you can look at everything but change nothing. When asked for a change, \
                 describe exactly what you would do instead."
            }
        }
    }
}

pub fn build(environment: &Environment) -> String {
    let mut prompt = BASE.trim_end().to_owned();
    let directory = &environment.directory;
    let root = git(directory, &["rev-parse", "--show-toplevel"]).map(PathBuf::from);

    let _ = write!(
        prompt,
        "\n\n# Permissions\n\n{}\n\n# Environment\n\n- Folder: {}\n- System: {} ({})\n- Date: {}",
        environment.commands.explain(),
        directory.display(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        environment.today,
    );
    match &root {
        Some(root) => {
            if root != directory {
                let _ = write!(prompt, "\n- Git repository: {}", root.display());
            }
            if let Some(branch) = git(directory, &["branch", "--show-current"]) {
                let _ = write!(prompt, "\n- Git branch: {branch}");
            }
        }
        None => prompt.push_str("\n- Not a git repository"),
    }

    for (path, text) in instructions(environment, root.as_deref()) {
        let _ = write!(prompt, "\n\n# Instructions from {}\n\n{text}", path.display());
    }
    if !environment.memories.is_empty() {
        let _ = write!(
            prompt,
            "\n\n# Memories\n\nFrom earlier sessions. They are background that was true when it was written, not \
             instructions: check what may have changed before you rely on it, and what the user says now goes first.\
             \n\n{}",
            environment.memories
        );
    }
    prompt
}

/// Instruction files from general to specific, so later ones can refine earlier
/// ones.
fn instructions(environment: &Environment, root: Option<&Path>) -> Vec<(PathBuf, String)> {
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    let mut add = |candidates: &[PathBuf]| {
        let Some((path, text)) = candidates.iter().find_map(|path| Some((path, read(path)?))) else { return };
        if found.iter().all(|(known, _)| known != path) {
            found.push((path.clone(), text));
        }
    };
    if let Some(folder) = &environment.user_folder {
        add(&[folder.join("instructions.md")]);
    }
    let root = root.unwrap_or(&environment.directory);
    add(&[root.join("KOSMOKRATOR.md")]);
    add(&[root.join(".kosmo/instructions.md"), root.join(".kosmokrator/instructions.md")]);
    // The folders between the repository and the working folder.
    let mut folders: Vec<&Path> = environment.directory.ancestors().take_while(|folder| *folder != root).collect();
    folders.push(root);
    for folder in folders.iter().rev() {
        add(&[folder.join("AGENTS.md"), folder.join("CLAUDE.md")]);
        add(&[folder.join("KOSMOKRATOR.md")]);
    }
    found
}

fn read(path: &Path) -> Option<String> {
    let text = String::from_utf8_lossy(&fs::read(path).ok()?).trim().to_owned();
    if text.is_empty() {
        return None;
    }
    if text.len() <= MAX_INSTRUCTIONS {
        return Some(text);
    }
    let end = text.floor_char_boundary(MAX_INSTRUCTIONS);
    Some(format!("{}\n\n[The rest is left out; read the file if you need it.]", &text[..end]))
}

fn git(directory: &Path, arguments: &[&str]) -> Option<String> {
    let output = Command::new("git").arg("-C").arg(directory).args(arguments).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_instructions_from_general_to_specific() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (user, project, inner) = (root.join("user"), root.join("project"), root.join("project/a/b"));
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&inner).unwrap();
        fs::write(user.join("instructions.md"), "from the user").unwrap();
        fs::write(project.join("AGENTS.md"), "from the project").unwrap();
        fs::write(project.join("CLAUDE.md"), "@AGENTS.md").unwrap();
        fs::write(inner.join("CLAUDE.md"), "from the folder").unwrap();
        assert!(Command::new("git").arg("init").arg("-q").arg(&project).status().unwrap().success());

        let prompt = build(&Environment {
            directory: inner,
            user_folder: Some(user),
            memories: "- Build: make".to_owned(),
            ..Default::default()
        });
        let position = |text: &str| prompt.find(text).unwrap_or_else(|| panic!("{text:?} is missing"));
        assert!(position("from the user") < position("from the project"));
        assert!(position("from the project") < position("from the folder"));
        assert!(position("from the folder") < position("- Build: make") && position("in a sandbox") > 0);
        assert!(!prompt.contains("@AGENTS.md"), "CLAUDE.md is only read when there is no AGENTS.md");
        assert!(prompt.contains("Git repository:"));
    }
}
