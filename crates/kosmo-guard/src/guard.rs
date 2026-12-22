use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use kosmo_agent::{Action, ApprovalRequest, Gate, Reach, Verdict};

use crate::{
    danger::{Danger, Places, danger, follows_rule},
    paths::{Protection, normalize, real_path},
    read_only::is_read_only,
    sandbox::{Policy, Sandbox},
    shell::Script,
};

/// What the user wrote in their settings.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    /// Commands that run without asking, such as `npm run *`.
    pub allow: Vec<String>,
    /// Commands that never run, also with Prometheus.
    pub deny: Vec<String>,
    /// More files that are neither read nor written.
    pub protect: Vec<String>,
    /// Folders outside the project that may be changed.
    pub writable: Vec<PathBuf>,
    /// Lets commands use the network without asking.
    pub network: bool,
    pub external: ExternalRules,
}

/// What tools of MCP servers may do.
#[derive(Debug, Clone, Default)]
pub struct ExternalRules {
    pub otherwise: Permission,
    pub servers: BTreeMap<String, ExternalRule>,
}

/// For one server: tools that say they change nothing, and all others.
#[derive(Debug, Clone, Default)]
pub struct ExternalRule {
    pub read: Option<Permission>,
    pub write: Option<Permission>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Permission {
    Allow,
    #[default]
    Ask,
    Deny,
}

impl ExternalRules {
    fn permission(&self, server: &str, read_only: bool) -> Permission {
        let rule = self.servers.get(server);
        rule.and_then(|rule| if read_only { rule.read } else { rule.write }).unwrap_or(self.otherwise)
    }
}

/// Decides what one agent may do. Agents of a session share what the user
/// allowed; each has its own folder.
#[derive(Clone)]
pub struct Guard {
    shared: Arc<Shared>,
    project: PathBuf,
    read_only: bool,
}

struct Shared {
    rules: Rules,
    protection: Protection,
    home: Option<PathBuf>,
    /// KosmoKrator's own folder, closed to commands.
    data: PathBuf,
    /// `None` when this system has none; then commands need approval.
    sandbox: Option<Sandbox>,
    prometheus: AtomicBool,
    granted: Mutex<HashSet<Grant>>,
}

/// Something the user allowed for the rest of the session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Grant {
    /// Changes in a folder.
    Folder(PathBuf),
    /// Commands that start with these words.
    Commands(Reach, Vec<String>),
    /// Exactly this command line.
    Line(Reach, String),
    External(String, String),
}

/// Everything a guard is built from.
pub struct GuardOptions {
    pub project: PathBuf,
    pub home: Option<PathBuf>,
    /// KosmoKrator's own folder, usually `~/.kosmo`.
    pub data: PathBuf,
    pub rules: Rules,
    pub sandbox: Option<Sandbox>,
    pub read_only: bool,
}

/// Programs whose first argument says what they do, so that a yes for
/// `cargo test` can cover other `cargo test` commands.
const WITH_SUBCOMMANDS: [&str; 19] = [
    "git",
    "gh",
    "cargo",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "composer",
    "go",
    "pip",
    "pip3",
    "uv",
    "poetry",
    "docker",
    "podman",
    "kubectl",
    "terraform",
    "make",
    "just",
];

impl Guard {
    pub fn new(options: GuardOptions) -> Self {
        let mut protection = Protection::new(options.home.as_deref(), options.rules.protect.clone());
        protection.private.extend(["auth.json", "config.yaml", "mcp.json"].map(|name| options.data.join(name)));
        Self {
            shared: Arc::new(Shared {
                protection,
                rules: options.rules,
                home: options.home,
                data: options.data,
                sandbox: options.sandbox,
                prometheus: AtomicBool::new(false),
                granted: Mutex::default(),
            }),
            project: options.project,
            read_only: options.read_only,
        }
    }

    /// The guard of another agent in the same session. It can be limited to
    /// reading, but never gets more than this one.
    pub fn for_agent(&self, project: PathBuf, read_only: bool) -> Self {
        Self { shared: self.shared.clone(), project, read_only: self.read_only || read_only }
    }

    /// Prometheus: nothing is asked any more. What is forbidden stays forbidden.
    pub fn set_prometheus(&self, on: bool) {
        self.shared.prometheus.store(on, Ordering::Relaxed);
    }

    pub fn prometheus(&self) -> bool {
        self.shared.prometheus.load(Ordering::Relaxed)
    }

    pub fn has_sandbox(&self) -> bool {
        self.shared.sandbox.is_some()
    }

    /// Whether the content of a file must stay out of the conversation. Searches
    /// leave such files out.
    pub fn is_secret(&self, path: &Path) -> bool {
        self.shared.protection.is_secret(path)
    }

    /// The sandbox for a command that was allowed, or `None` when it runs freely.
    pub fn contain(&self, reach: Reach) -> Option<(Sandbox, Policy)> {
        let sandbox = self.shared.sandbox.clone()?;
        if !self.read_only && (reach == Reach::Full || self.prometheus()) {
            return None;
        }
        let network = !self.read_only && (reach == Reach::Network || self.shared.rules.network);
        let writable = if self.read_only { Vec::new() } else { self.writable() };
        let policy = Policy::new(
            &self.project,
            writable,
            network,
            self.shared.home.as_deref(),
            &self.shared.data,
            &self.shared.protection.private,
        );
        Some((sandbox, policy))
    }

    fn writable(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.project.clone()];
        folders.extend(self.shared.rules.writable.iter().cloned());
        folders.extend(self.granted().iter().filter_map(|grant| match grant {
            Grant::Folder(folder) => Some(folder.clone()),
            _ => None,
        }));
        folders
    }

    fn granted(&self) -> MutexGuard<'_, HashSet<Grant>> {
        self.shared.granted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn judge(&self, action: &Action) -> Verdict {
        let deny = |reason: &str| Verdict::Deny { reason: reason.to_owned() };
        match action {
            Action::Read { path } if self.shared.protection.is_secret(path) => {
                deny("this file holds secrets or private data, which stay out of the conversation.")
            }
            Action::Read { .. } | Action::Network { .. } => Verdict::Allow,
            Action::Write { .. } if self.read_only => deny("this session is read-only."),
            Action::Write { path } => self.judge_write(path),
            Action::Command { command, reach, .. } => self.judge_command(command, *reach),
            Action::External { server, tool, read_only, .. } => {
                let permission = self.shared.rules.external.permission(server, *read_only);
                if permission == Permission::Deny {
                    return Verdict::Deny { reason: format!("the settings forbid this for the MCP server {server}.") };
                }
                if self.read_only && !read_only {
                    return deny("this session is read-only.");
                }
                let granted = || self.granted().contains(&Grant::External(server.clone(), tool.clone()));
                if permission == Permission::Allow || (self.prometheus() && !self.read_only) || granted() {
                    return Verdict::Allow;
                }
                let claim = if *read_only { " The server says that this changes nothing." } else { "" };
                Verdict::Ask {
                    reason: format!("It uses {tool} of the MCP server {server}.{claim}"),
                    session: format!("{tool} of {server}"),
                }
            }
        }
    }

    fn judge_write(&self, path: &Path) -> Verdict {
        if self.shared.protection.is_protected(path) {
            return Verdict::Deny {
                reason: "this file is protected, because it holds secrets or makes other programs run something."
                    .to_owned(),
            };
        }
        let real = real_path(path);
        let inside = real.as_ref().is_some_and(|real| {
            self.writable().iter().any(|folder| real.starts_with(real_path(folder).as_ref().unwrap_or(folder)))
        });
        if inside || self.prometheus() {
            return Verdict::Allow;
        }
        let reason = match &real {
            Some(real) if *real != normalize(path) => format!("It writes outside the project: {}", real.display()),
            Some(_) => "It writes outside the project.".to_owned(),
            None => "It writes through a link that leads nowhere.".to_owned(),
        };
        Verdict::Ask { reason, session: format!("changes in {}", folder_of(path).display()) }
    }

    fn judge_command(&self, command: &str, reach: Reach) -> Verdict {
        let script = Script::parse(command);
        let started = script.started();
        let places = Places { project: self.project.clone(), home: self.shared.home.clone() };
        let danger = danger(&script, &places);
        if let Some(Danger::Forbidden(reason)) = danger {
            return Verdict::Deny { reason };
        }
        let rules = &self.shared.rules;
        if let Some(rule) = rules.deny.iter().find(|rule| started.iter().any(|words| follows_rule(rule, words))) {
            return Verdict::Deny { reason: format!("the settings forbid `{rule}`.") };
        }
        let secret = script.words().any(|word| self.names_secret(&word.text, word.pattern));

        if self.read_only {
            if self.has_sandbox() && !secret {
                return Verdict::Allow;
            }
            if is_read_only(&script) && !secret {
                return Verdict::Allow;
            }
            return Verdict::Deny { reason: "this session is read-only.".to_owned() };
        }
        if self.prometheus()
            || self.granted().contains(&Grant::Line(reach, command.to_owned()))
            || (script.plain && !started.is_empty() && started.iter().all(|words| self.is_allowed(words, reach)))
        {
            return Verdict::Allow;
        }

        let exact = "exactly this command".to_owned();
        if secret {
            return Verdict::Ask { reason: "It uses a file with secrets or private data.".to_owned(), session: exact };
        }
        if let Some(Danger::Careful(reason)) = danger {
            return Verdict::Ask { reason, session: exact };
        }
        let session = match prefixes(&script) {
            Some(prefixes) => {
                prefixes.iter().map(|words| format!("`{}` commands", words.join(" "))).collect::<Vec<_>>().join(" and ")
            }
            None => exact,
        };
        let reason = match reach {
            Reach::Project if self.has_sandbox() || is_read_only(&script) => return Verdict::Allow,
            Reach::Project => "This system has no sandbox, so the command can do anything you can.",
            Reach::Network if rules.network && self.has_sandbox() => return Verdict::Allow,
            Reach::Network => "It uses the network.",
            Reach::Full => "It runs outside the sandbox and can do anything you can.",
        };
        Verdict::Ask { reason: reason.to_owned(), session }
    }

    fn is_allowed(&self, words: &[String], reach: Reach) -> bool {
        self.shared.rules.allow.iter().any(|rule| follows_rule(rule, words))
            || self.granted().iter().any(|grant| {
                matches!(grant, Grant::Commands(granted, prefix) if *granted >= reach && words.starts_with(prefix))
            })
    }

    /// Whether a word of a command points to a secret, also as `--file=.env` or
    /// `HEAD:.env`.
    fn names_secret(&self, word: &str, pattern: bool) -> bool {
        let protection = &self.shared.protection;
        let home = self.shared.home.as_deref();
        let expand = |text: &str| match (text.strip_prefix("~/").or_else(|| text.strip_prefix("$HOME/")), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => self.project.join(text),
        };
        word.match_indices(['=', ':', ',', '@'])
            .map(|(index, _)| index + 1)
            .chain([0])
            .map(|start| &word[start..])
            .filter(|part| !part.is_empty() && !part.contains(char::is_whitespace))
            .any(|part| {
                protection.is_secret(&expand(part))
                    // `.en?` and `.e*` can become `.env`.
                    || (pattern
                        && part.rsplit('/').next().is_some_and(|name| {
                            name.starts_with(".e") && crate::paths::glob(name, ".env")
                        }))
            })
    }
}

fn folder_of(path: &Path) -> PathBuf {
    let path = real_path(path).unwrap_or_else(|| normalize(path));
    path.parent().map(Path::to_path_buf).unwrap_or(path)
}

/// The beginnings that stand for the commands of a script, when each of them
/// says enough: `cargo test`, but not `python`.
fn prefixes(script: &Script) -> Option<Vec<Vec<String>>> {
    if !script.plain {
        return None;
    }
    let mut prefixes: Vec<Vec<String>> = Vec::new();
    for words in script.started() {
        let subcommand = words.get(1).filter(|word| {
            WITH_SUBCOMMANDS.contains(&words[0].as_str())
                && word.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':'))
                && !word.starts_with('-')
        })?;
        // `npm run` and similar only say something with the name of the script.
        let needs_name = matches!(subcommand.as_str(), "run" | "exec" | "x" | "dlx" | "compose");
        let length = if needs_name { 3 } else { 2 };
        let prefix = words.get(..length)?.to_vec();
        if prefix.last()?.starts_with('-') {
            return None;
        }
        if !prefixes.contains(&prefix) {
            prefixes.push(prefix);
        }
    }
    (!prefixes.is_empty()).then_some(prefixes)
}

#[async_trait]
impl Gate for Guard {
    async fn check(&self, _: &str, actions: &[Action]) -> Verdict {
        let mut result = Verdict::Allow;
        for action in actions {
            match self.judge(action) {
                Verdict::Allow => {}
                deny @ Verdict::Deny { .. } => return deny,
                Verdict::Ask { reason, session } => {
                    result = match result {
                        Verdict::Ask { reason: first, session: other } if other != session => {
                            Verdict::Ask { reason: first, session: format!("{other} and {session}") }
                        }
                        Verdict::Ask { .. } => result,
                        _ => Verdict::Ask { reason, session },
                    };
                }
            }
        }
        result
    }

    fn remember(&self, request: &ApprovalRequest) {
        for action in &request.actions {
            // Only what had to be asked is remembered.
            if !matches!(self.judge(action), Verdict::Ask { .. }) {
                continue;
            }
            match action {
                Action::Write { path } => {
                    self.granted().insert(Grant::Folder(folder_of(path)));
                }
                Action::Command { command, reach, .. } => {
                    let script = Script::parse(command);
                    let places = Places { project: self.project.clone(), home: self.shared.home.clone() };
                    let harmless = danger(&script, &places).is_none()
                        && !script.words().any(|word| self.names_secret(&word.text, word.pattern));
                    match prefixes(&script).filter(|_| harmless) {
                        Some(prefixes) => {
                            self.granted().extend(prefixes.into_iter().map(|words| Grant::Commands(*reach, words)));
                        }
                        None => {
                            self.granted().insert(Grant::Line(*reach, command.clone()));
                        }
                    }
                }
                Action::External { server, tool, .. } => {
                    self.granted().insert(Grant::External(server.clone(), tool.clone()));
                }
                Action::Read { .. } | Action::Network { .. } => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink};

    use super::*;

    struct World {
        _temp: tempfile::TempDir,
        root: PathBuf,
    }

    impl World {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            fs::create_dir_all(root.join("home/project/src")).unwrap();
            fs::create_dir_all(root.join("home/.ssh")).unwrap();
            fs::write(root.join("home/project/.env"), "").unwrap();
            fs::write(root.join("home/other"), "").unwrap();
            Self { _temp: temp, root }
        }

        fn guard(&self, sandbox: bool, change: impl FnOnce(&mut GuardOptions)) -> Guard {
            let mut options = GuardOptions {
                project: self.root.join("home/project"),
                home: Some(self.root.join("home")),
                data: self.root.join("home/.kosmo"),
                rules: Rules::default(),
                sandbox: sandbox.then(Sandbox::pretend),
                read_only: false,
            };
            change(&mut options);
            Guard::new(options)
        }

        fn read(&self, path: &str) -> Action {
            Action::Read { path: self.root.join("home/project").join(path) }
        }

        fn write(&self, path: &str) -> Action {
            Action::Write { path: self.root.join("home/project").join(path) }
        }
    }

    fn run(command: &str, reach: Reach) -> Action {
        Action::Command { command: command.to_owned(), reach, reason: None }
    }

    fn verdict(guard: &Guard, action: &Action) -> &'static str {
        match guard.judge(action) {
            Verdict::Allow => "allow",
            Verdict::Ask { .. } => "ask",
            Verdict::Deny { .. } => "deny",
        }
    }

    fn approve(guard: &Guard, action: Action) {
        guard.remember(&ApprovalRequest {
            call_id: String::new(),
            tool: String::new(),
            actions: vec![action],
            reason: String::new(),
            session: String::new(),
        });
    }

    #[test]
    fn files() {
        let world = World::new();
        let project = world.root.join("home/project");
        symlink(world.root.join("home/other"), project.join("link")).unwrap();
        symlink(world.root.join("home/new"), project.join("dangling")).unwrap();
        symlink(world.root.join("home/.ssh"), project.join("keys")).unwrap();
        symlink(project.join(".env"), project.join("settings")).unwrap();
        let guard = world.guard(true, |_| {});

        for (action, expected) in [
            (world.read("src/a"), "allow"),
            (world.read("../other"), "allow"),
            (world.read(".env"), "deny"),
            (world.read("settings"), "deny"),
            (world.read("keys/id"), "deny"),
            (world.read("../.ssh/config"), "deny"),
            (world.read("../.kosmo/config.yaml"), "deny"),
            (world.read(".git/config"), "allow"),
            (world.write("src/new/file"), "allow"),
            (world.write("src/../../other"), "ask"),
            (world.write("link"), "ask"),
            (world.write("dangling"), "ask"),
            (world.write("../project-2/x"), "ask"),
            (world.write(".env"), "deny"),
            (world.write("settings"), "deny"),
            (world.write(".git/hooks/pre-commit"), "deny"),
            (world.write("vendor/x/.git/config"), "deny"),
        ] {
            assert_eq!(verdict(&guard, &action), expected, "{action:?}");
        }

        approve(&guard, world.write("../project-2/x"));
        assert_eq!(verdict(&guard, &world.write("../project-2/sub/y")), "allow");
        assert_eq!(verdict(&guard, &world.write("../project-3/x")), "ask");
        assert_eq!(verdict(&guard, &world.write("../project-2/.env")), "deny");
    }

    #[test]
    fn commands_in_the_sandbox() {
        let world = World::new();
        let guard = world.guard(true, |options| {
            options.rules.allow = vec!["npm run *".into()];
            options.rules.deny = vec!["terraform destroy".into()];
        });
        for (command, reach, expected) in [
            ("cargo test && python x.py > out", Reach::Project, "allow"),
            ("rm -rf target", Reach::Project, "allow"),
            ("rm -rf src", Reach::Project, "ask"),
            ("git push", Reach::Project, "ask"),
            ("cat .env", Reach::Project, "ask"),
            ("cat ./src/../.env", Reach::Project, "ask"),
            ("cat .en?", Reach::Project, "ask"),
            ("cat ~/.ssh/id", Reach::Project, "ask"),
            ("git show HEAD:.env", Reach::Project, "ask"),
            ("tar --file=.env", Reach::Project, "ask"),
            ("echo $(cat .env)", Reach::Project, "ask"),
            ("python x.py < .env", Reach::Project, "ask"),
            ("cat .env.example", Reach::Project, "allow"),
            ("git commit -m 'read .env from the environment'", Reach::Project, "allow"),
            ("npm install", Reach::Network, "ask"),
            ("ls", Reach::Full, "ask"),
            ("npm run build", Reach::Full, "allow"),
            ("npm run build && curl x", Reach::Full, "ask"),
            ("npm run build > ~/x", Reach::Full, "ask"),
            ("npm run $(curl x)", Reach::Full, "ask"),
            ("PATH=. npm run build", Reach::Full, "ask"),
            ("sudo npm run build", Reach::Full, "ask"),
            ("terraform -chdir=x destroy", Reach::Full, "deny"),
            ("rm -rf /", Reach::Project, "deny"),
        ] {
            assert_eq!(verdict(&guard, &run(command, reach)), expected, "{command} {reach:?}");
        }
    }

    #[test]
    fn a_yes_covers_similar_commands_only() {
        let world = World::new();
        let guard = world.guard(true, |_| {});
        approve(&guard, run("cargo fetch && npm run build", Reach::Network));
        for (command, reach, expected) in [
            ("cargo fetch --locked", Reach::Network, "allow"),
            ("npm run build -- --watch", Reach::Network, "allow"),
            ("npm run deploy", Reach::Network, "ask"),
            ("cargo install x", Reach::Network, "ask"),
            ("cargo fetch", Reach::Full, "ask"),
            ("cargo fetch; curl x", Reach::Network, "ask"),
            ("cargo fetch $(curl x)", Reach::Network, "ask"),
        ] {
            assert_eq!(verdict(&guard, &run(command, reach)), expected, "{command}");
        }
        for command in ["python x.py", "git push", "bash -c 'npm ci'", "curl https://a"] {
            approve(&guard, run(command, Reach::Full));
            assert_eq!(verdict(&guard, &run(command, Reach::Full)), "allow", "{command}");
            assert_eq!(verdict(&guard, &run(&format!("{command} more"), Reach::Full)), "ask", "{command}");
        }
        let Verdict::Ask { session, .. } = guard.judge(&run("go get x", Reach::Network)) else { panic!() };
        assert_eq!(session, "`go get` commands");
        let Verdict::Ask { session, .. } = guard.judge(&run("wget x", Reach::Network)) else { panic!() };
        assert_eq!(session, "exactly this command");
    }

    #[test]
    fn commands_without_a_sandbox() {
        let world = World::new();
        let guard = world.guard(false, |_| {});
        for (command, expected) in
            [("git status && ls", "allow"), ("cargo test", "ask"), ("echo x > y", "ask"), ("cat .env", "ask")]
        {
            assert_eq!(verdict(&guard, &run(command, Reach::Project)), expected, "{command}");
        }
        assert!(guard.contain(Reach::Project).is_none());
    }

    #[test]
    fn read_only_agents_stay_read_only() {
        let world = World::new();
        for (sandbox, script) in [(true, "allow"), (false, "deny")] {
            let guard = world.guard(sandbox, |options| options.rules.allow = vec!["npm run *".into()]);
            let agent = guard.for_agent(world.root.join("home/project"), true);
            guard.set_prometheus(true);
            assert_eq!(verdict(&agent, &world.write("src/a")), "deny");
            assert_eq!(verdict(&agent, &run("python x.py", Reach::Full)), script);
            assert_eq!(verdict(&agent, &run("git log", Reach::Project)), "allow");
            assert_eq!(verdict(&agent, &run("cat .env", Reach::Project)), "deny");
            assert_eq!(agent.contain(Reach::Full).is_some(), sandbox, "even Prometheus leaves it in the sandbox");
            assert!(agent.for_agent(world.root.clone(), false).read_only);
        }
    }

    #[test]
    fn prometheus_only_skips_questions() {
        let world = World::new();
        let guard = world.guard(true, |options| options.rules.deny = vec!["git push --force".into()]);
        guard.set_prometheus(true);
        for (action, expected) in [
            (world.write("../x"), "allow"),
            (world.write(".env"), "deny"),
            (world.read("../.ssh/id"), "deny"),
            (run("git push", Reach::Full), "allow"),
            (run("git push origin main --force", Reach::Full), "deny"),
            (run("rm -rf ~", Reach::Full), "deny"),
        ] {
            assert_eq!(verdict(&guard, &action), expected, "{action:?}");
        }
        assert!(guard.contain(Reach::Project).is_none());
    }

    /// Compares with what the PHP version refused outright; `kosmo-tools` has
    /// the recordings. Now the user is asked about most of it.
    #[test]
    fn what_was_forbidden_is_at_least_asked_about() {
        let recorded = include_str!("../../kosmo-tools/tests/php/recorded.json");
        let recorded: serde_json::Value = serde_json::from_str(recorded).unwrap();
        let world = World::new();
        let guard = world.guard(true, |_| {});
        // Builds create this folder again.
        let harmless = ["rm -rf build", "rm -r build"];
        for entry in recorded["commands"].as_array().unwrap() {
            let command = entry["command"].as_str().unwrap();
            let refused = entry["denied"] == true && !harmless.contains(&command);
            let now = verdict(&guard, &run(command, Reach::Project));
            assert!(now != "allow" || !refused, "{command}");
        }
        for command in ["rm -rf /", "rm -fr ~", "mkfs.ext4 /dev/sda1", "dd if=/dev/zero of=/dev/sda"] {
            assert_eq!(verdict(&guard, &run(command, Reach::Project)), "deny", "{command}");
        }
    }

    #[test]
    fn tools_of_servers_follow_the_settings() {
        let rule = |read, write| ExternalRule { read, write };
        let mut rules = Rules::default();
        rules.external.servers = BTreeMap::from([
            ("open".to_owned(), rule(Some(Permission::Allow), None)),
            ("closed".to_owned(), rule(None, Some(Permission::Deny))),
        ]);
        let folder = tempfile::tempdir().unwrap();
        let guard = Guard::new(GuardOptions {
            project: folder.path().to_owned(),
            home: None,
            data: folder.path().join("data"),
            rules,
            sandbox: None,
            read_only: false,
        });
        let action = |server: &str, read_only| Action::External {
            server: server.to_owned(),
            tool: "t".to_owned(),
            arguments: serde_json::Value::Null,
            read_only,
        };
        let asks = |verdict| matches!(verdict, Verdict::Ask { .. });
        assert_eq!(guard.judge(&action("open", true)), Verdict::Allow);
        assert!(asks(guard.judge(&action("open", false))) && asks(guard.judge(&action("other", true))));
        guard.set_prometheus(true);
        assert_eq!(guard.judge(&action("other", false)), Verdict::Allow);
        assert!(matches!(guard.judge(&action("closed", false)), Verdict::Deny { .. }));
        let reader = guard.for_agent(folder.path().to_owned(), true);
        assert!(matches!(reader.judge(&action("open", false)), Verdict::Deny { .. }));
        assert!(asks(reader.judge(&action("other", true))), "what a server says about itself is not enough");
        assert_eq!(reader.judge(&action("open", true)), Verdict::Allow);
    }
}
