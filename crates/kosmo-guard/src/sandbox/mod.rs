//! Runs commands with limits the operating system enforces.
//!
//! A contained command can read most files and change only the project, the
//! temporary folder and a cache of its own. It has no network unless allowed.
//! Linux uses namespaces, or Landlock where those are switched off; macOS uses
//! Seatbelt.

#[cfg(target_os = "linux")]
mod landlock;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod namespaces;
#[cfg(any(target_os = "macos", test))]
mod seatbelt;

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};

/// The hidden subcommand with which the program starts itself as a helper.
const HELPER: &str = "__sandbox";

/// The limits of one command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    /// Folders that may be changed.
    writable: Vec<PathBuf>,
    /// Files and folders inside them that may not, because they make git run
    /// programs later, outside the sandbox.
    protected: Vec<PathBuf>,
    /// Not even readable.
    hidden: Vec<PathBuf>,
    network: bool,
    /// Where caches go that would otherwise end up in the home folder.
    cache: Option<PathBuf>,
}

impl Policy {
    pub(crate) fn new(
        project: &Path,
        mut writable: Vec<PathBuf>,
        network: bool,
        home: Option<&Path>,
        data: &Path,
        private: &[PathBuf],
    ) -> Self {
        let mut protected = Vec::new();
        if !writable.is_empty()
            && let Some(git) = GitFolders::find(project)
        {
            // Its own entry makes it a mount, which can't be moved out of the way.
            writable.push(git.common.clone());
            protected
                .extend(["config", "config.worktree", "hooks", "modules", "info"].map(|name| git.common.join(name)));
            protected.push(git.own.join("config.worktree"));
            if git.link.is_file() {
                protected.push(git.link);
            }
        }
        let cache = data.join("data/sandbox-cache");
        let cache = (!network && fs::create_dir_all(&cache).is_ok()).then_some(cache);
        writable.extend(cache.clone());
        if network && let Some(home) = home {
            const CACHES: [&str; 8] = [
                ".cache",
                ".npm",
                ".cargo/registry",
                ".cargo/git",
                "go/pkg/mod",
                ".local/share/pnpm",
                ".composer/cache",
                "Library/Caches",
            ];
            writable.extend(CACHES.map(|name| home.join(name)));
        }
        writable.push(std::env::temp_dir());
        writable.push(PathBuf::from("/tmp"));

        // The project may be in a temporary folder itself.
        let sockets = sockets().into_iter().filter(|path| !project.starts_with(path));
        Self {
            writable: existing(writable),
            protected: existing(protected),
            hidden: existing(private.iter().cloned().chain(sockets)),
            network,
            cache,
        }
    }

    /// Prepares a command so that it can't reach the user's other programs.
    fn clean_environment(&self, command: &mut Command) {
        for (name, _) in std::env::vars_os() {
            if is_sensitive(&name.to_string_lossy()) {
                command.env_remove(name);
            }
        }
        if let Some(cache) = &self.cache {
            command.env("XDG_CACHE_HOME", cache).env("npm_config_cache", cache.join("npm"));
        }
    }
}

/// Real paths of what exists, without duplicates.
fn existing(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    for path in paths {
        if let Ok(path) = path.canonicalize()
            && !found.contains(&path)
        {
            found.push(path);
        }
    }
    found
}

/// Variables that hold credentials or lead to other programs of the user.
fn is_sensitive(name: &str) -> bool {
    const SESSION: [&str; 7] = [
        "DBUS_SESSION_BUS_ADDRESS",
        "DISPLAY",
        "GPG_AGENT_INFO",
        "SSH_AUTH_SOCK",
        "TMUX",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
    ];
    let name = name.to_uppercase();
    SESSION.contains(&name.as_str())
        || name.split('_').any(|part| {
            matches!(part, "KEY" | "APIKEY" | "TOKEN" | "SECRET" | "SECRETS" | "PASSWORD" | "PASSWD" | "CREDENTIALS")
        })
}

/// Sockets and folders with sockets: through them a command could ask a program
/// outside the sandbox to do its work.
fn sockets() -> Vec<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    // Programs on NixOS, and where to look up names on many systems.
    let mut keep: Vec<PathBuf> = ["current-system", "booted-system", "wrappers", "opengl-driver"]
        .map(|name| Path::new("/run").join(name))
        .into();
    keep.extend(fs::canonicalize("/etc/resolv.conf"));
    let mut found = Vec::new();
    everything_but(&keep, Path::new("/run"), &mut found);
    let folders = [PathBuf::from("/tmp"), std::env::temp_dir()];
    for entry in folders.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten() {
        let is_socket = |entry: &fs::DirEntry| entry.file_type().is_ok_and(|kind| kind.is_socket());
        let holds_sockets =
            || fs::read_dir(entry.path()).into_iter().flatten().flatten().any(|inner| is_socket(&inner));
        if is_socket(&entry) || (entry.file_type().is_ok_and(|kind| kind.is_dir()) && holds_sockets()) {
            found.push(entry.path());
        }
    }
    found
}

/// Lists what is in a folder, in as few paths as possible, without `keep`.
fn everything_but(keep: &[PathBuf], folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if keep.contains(&path) {
            continue;
        }
        if keep.iter().any(|kept| kept.starts_with(&path)) {
            everything_but(keep, &path, found);
        } else {
            found.push(path);
        }
    }
}

struct GitFolders {
    /// `.git` in the project: a folder, or a file in a worktree or submodule.
    link: PathBuf,
    /// What belongs to this worktree only.
    own: PathBuf,
    /// What all worktrees share.
    common: PathBuf,
}

impl GitFolders {
    fn find(project: &Path) -> Option<Self> {
        let link = project.ancestors().map(|folder| folder.join(".git")).find(|path| path.exists())?;
        if link.is_dir() {
            return Some(Self { own: link.clone(), common: link.clone(), link });
        }
        let read = |path: &Path| Some(fs::read_to_string(path).ok()?.trim().to_owned());
        let own = link.parent()?.join(read(&link)?.strip_prefix("gitdir:")?.trim());
        // The project could have been prepared to point anywhere.
        if !own.join("HEAD").is_file() {
            return None;
        }
        let common = match read(&own.join("commondir")) {
            Some(path) => own.join(path),
            None => own.clone(),
        };
        let is_repository = common.join("HEAD").is_file() && common.join("objects").is_dir();
        is_repository.then_some(Self { link, own, common })
    }
}

/// A way to contain commands that works on this system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    kind: Kind,
    /// This program, which prepares the sandbox and then starts the command.
    helper: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Kind {
    Namespaces,
    Landlock,
    Seatbelt,
}

impl Kind {
    const ALL: [(&'static str, Self); 3] =
        [("namespaces", Self::Namespaces), ("landlock", Self::Landlock), ("seatbelt", Self::Seatbelt)];

    /// What this system could have, the best first.
    const HERE: &[Self] = if cfg!(target_os = "linux") {
        &[Self::Namespaces, Self::Landlock]
    } else if cfg!(target_os = "macos") {
        &[Self::Seatbelt]
    } else {
        &[]
    };

    fn name(self) -> &'static str {
        Self::ALL.iter().find(|(_, kind)| *kind == self).map_or("", |(name, _)| name)
    }
}

impl Sandbox {
    /// Tries what this system offers. `helper` is a program that calls
    /// [`run_helper`] first thing in `main`, normally the running one.
    pub fn detect(helper: &Path) -> Option<Self> {
        Kind::HERE.iter().map(|kind| Self { kind: *kind, helper: helper.to_owned() }).find(Self::works)
    }

    /// Only this kind, for tests.
    #[doc(hidden)]
    pub fn only(name: &str, helper: &Path) -> Option<Self> {
        let (_, kind) = *Kind::ALL.iter().find(|(known, kind)| *known == name && Kind::HERE.contains(kind))?;
        Some(Self { kind, helper: helper.to_owned() }).filter(Self::works)
    }

    #[cfg(test)]
    pub(crate) fn pretend() -> Self {
        Self { kind: Kind::Namespaces, helper: PathBuf::new() }
    }

    pub fn name(&self) -> &'static str {
        self.kind.name()
    }

    fn works(&self) -> bool {
        let policy = Policy {
            writable: existing([std::env::temp_dir()]),
            protected: Vec::new(),
            hidden: Vec::new(),
            network: false,
            cache: None,
        };
        self.command(&policy, Path::new("/"), "true", &[]).output().is_ok_and(|output| output.status.success())
    }

    /// The command that runs a program within the limits of the policy.
    pub fn command(&self, policy: &Policy, directory: &Path, program: &str, arguments: &[&str]) -> Command {
        let mut command;
        #[cfg(target_os = "macos")]
        {
            command = Command::new("/usr/bin/sandbox-exec");
            command.args(["-p", &seatbelt::profile(policy)]);
        }
        #[cfg(not(target_os = "macos"))]
        {
            command = Command::new(&self.helper);
            command.args([HELPER, self.kind.name(), &serde_json::to_string(policy).unwrap_or_default()]);
            command.arg(directory);
        }
        command.arg(program).args(arguments).current_dir(directory);
        policy.clean_environment(&mut command);
        command
    }
}

/// Turns this process into a contained command when it was started as the
/// sandbox helper; returns otherwise. Has to be called before the program starts
/// any threads.
pub fn run_helper() {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().is_none_or(|first| first != HELPER) {
        return;
    }
    let error = match helper(arguments.collect()) {
        Ok(code) => std::process::exit(code),
        Err(error) => error,
    };
    eprintln!("The sandbox could not start: {error}");
    std::process::exit(126);
}

#[cfg(target_os = "linux")]
fn helper(arguments: Vec<OsString>) -> Result<i32, String> {
    let [kind, policy, directory, program @ ..] = arguments.as_slice() else {
        return Err("arguments are missing".to_owned());
    };
    let policy: Policy = serde_json::from_slice(policy.as_encoded_bytes()).map_err(|error| error.to_string())?;
    let run = match kind.to_str() {
        Some("namespaces") => namespaces::run,
        Some("landlock") => landlock::run,
        _ => return Err("this kind is unknown".to_owned()),
    };
    run(&policy, Path::new(directory), program).map_err(|error| error.to_string())
}

#[cfg(not(target_os = "linux"))]
fn helper(_: Vec<OsString>) -> Result<i32, String> {
    Err("this system needs no helper".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_sensitive_variables() {
        for name in
            ["ZAI_API_KEY", "github_token", "AWS_SECRET_ACCESS_KEY", "PGPASSWORD_KEY", "SSH_AUTH_SOCK", "DB_PASSWORD"]
        {
            assert!(is_sensitive(name), "{name}");
        }
        for name in ["PATH", "HOME", "KEYBOARD", "MONKEY_ISLAND", "TOKENIZERS_PARALLELISM", "XDG_CONFIG_HOME"] {
            assert!(!is_sensitive(name), "{name}");
        }
    }

    #[test]
    fn hides_everything_around_what_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        fs::create_dir_all(path("systemd/resolve")).unwrap();
        for name in ["docker.sock", "systemd/private", "systemd/resolve/stub.conf", "systemd/resolve/socket"] {
            fs::write(path(name), "").unwrap();
        }
        let mut found = Vec::new();
        everything_but(&[path("systemd/resolve/stub.conf")], folder.path(), &mut found);
        found.sort();
        assert_eq!(found, [path("docker.sock"), path("systemd/private"), path("systemd/resolve/socket")]);
    }

    #[test]
    fn finds_git_folders_of_worktrees() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let git = |arguments: &[&str]| {
            let status = Command::new("git").arg("-C").arg(root.join("main")).args(arguments).output().unwrap().status;
            assert!(status.success(), "{arguments:?}");
        };
        fs::create_dir(root.join("main")).unwrap();
        git(&["init", "-q"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"]);
        git(&["worktree", "add", "-q", "../other"]);

        let found = GitFolders::find(&root.join("other")).unwrap();
        assert_eq!(found.common.canonicalize().unwrap(), root.join("main/.git"));
        assert_eq!(found.own.canonicalize().unwrap(), root.join("main/.git/worktrees/other"));
        assert_eq!(GitFolders::find(&root.join("main")).unwrap().common, root.join("main/.git"));

        fs::create_dir(root.join("fake")).unwrap();
        fs::write(root.join("fake/.git"), "gitdir: /etc").unwrap();
        assert!(GitFolders::find(&root.join("fake")).is_none());
    }
}
