use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use kosmo_llm::Effort;

/// A coding agent for the terminal.
#[derive(Debug, Clone, Parser)]
#[command(name = "kosmo", version, args_conflicts_with_subcommands = true)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// A task to do without interaction. Text from a pipe is added to it
    pub prompt: Option<String>,

    /// Do one task without interaction; the default when a task is given
    #[arg(short, long)]
    pub print: bool,

    #[arg(short, long, value_enum, default_value_t)]
    pub output_format: OutputFormat,

    /// The model, optionally with its provider: `claude-opus-5-5` or `openrouter/z-ai/glm-5.2`
    #[arg(short, long)]
    pub model: Option<String>,

    #[arg(long)]
    pub provider: Option<String>,

    /// How hard the model thinks: off, low, medium, high, xhigh or max
    #[arg(long)]
    pub effort: Option<Effort>,

    /// Go on with the latest session of this project
    #[arg(short, long = "continue", visible_alias = "resume")]
    pub continue_last: bool,

    /// Go on with this session
    #[arg(long, value_name = "ID", conflicts_with = "continue_last")]
    pub session: Option<String>,

    /// Don't save this session
    #[arg(long, conflicts_with_all = ["continue_last", "session"])]
    pub no_session: bool,

    /// Stop a task after this many answers of the model
    #[arg(short = 't', long, value_name = "NUMBER", value_parser = clap::value_parser!(u32).range(1..))]
    pub max_turns: Option<u32>,

    /// Stop a task after this many seconds
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,

    /// Stop when this much is spent, in US dollars; covers all agents
    #[arg(long, value_name = "DOLLARS", value_parser = dollars)]
    pub budget: Option<f64>,

    /// Prometheus: work without asking for permission
    #[arg(long, visible_alias = "prometheus", conflicts_with = "read_only")]
    pub yolo: bool,

    /// Only look, never change anything
    #[arg(long)]
    pub read_only: bool,

    /// Replace the system prompt
    #[arg(long, value_name = "TEXT")]
    pub system_prompt: Option<String>,

    /// Add to the system prompt
    #[arg(long, value_name = "TEXT")]
    pub append_system_prompt: Option<String>,

    /// Keep the conversation in the terminal's own scrollback instead of using the full screen
    #[arg(long)]
    pub inline: bool,

    /// Chat line by line, for terminals that can't show the interface
    #[arg(long, conflicts_with = "inline")]
    pub plain: bool,

    /// Nothing moves on its own
    #[arg(long)]
    pub no_animation: bool,

    // Options of the PHP version. They still work, so that scripts keep running.
    #[arg(long, hide = true)]
    mode: Option<String>,
    #[arg(long, hide = true)]
    permission_mode: Option<String>,
    #[arg(long, hide = true)]
    renderer: Option<String>,
}

fn dollars(text: &str) -> Result<f64, String> {
    let amount = text.trim_start_matches('$').parse().ok().filter(|amount: &f64| amount.is_finite() && *amount > 0.0);
    amount.ok_or_else(|| "give an amount above 0, such as 2.50".to_owned())
}

#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    /// Use all settings and MCP servers of this project, after you reviewed them
    Trust {
        /// Stop trusting this project
        #[arg(long, conflicts_with = "status")]
        revoke: bool,
        /// Only show what is trusted
        #[arg(long)]
        status: bool,
    },
    /// List earlier sessions
    Sessions {
        /// Of all projects
        #[arg(long)]
        all: bool,
        #[arg(long, value_name = "NUMBER", default_value_t = 20)]
        limit: usize,
    },
    /// Enter the key of a provider, or sign in with ChatGPT: `kosmo login codex`
    Login {
        /// Without one, shows what there is a key for
        provider: Option<String>,
        /// Sign in with a code on another device
        #[arg(long)]
        device: bool,
    },
    /// Forget the key or the login of a provider
    Logout { provider: String },
    /// MCP servers, whose tools the agent can use
    Mcp {
        #[command(subcommand)]
        command: Option<McpCommand>,
    },
    /// Take over sessions, memories and keys that the PHP version (0.x) saved since the first start
    Import {
        /// Another database than the usual one
        file: Option<PathBuf>,
    },
    /// Get the newest release
    Update {
        /// Only say whether there is one
        #[arg(long)]
        check: bool,
        /// Also take versions that are not finished
        #[arg(long)]
        beta: bool,
    },
    /// Work for an editor or another program, over the Agent Client Protocol
    Acp(AcpOptions),
}

#[derive(Debug, Clone, clap::Args)]
pub struct AcpOptions {
    /// Only ask for a key or a login, then end
    #[arg(long)]
    pub login: bool,
    #[arg(short, long)]
    pub model: Option<String>,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub effort: Option<Effort>,
    /// Prometheus: work without asking for permission
    #[arg(long, visible_alias = "prometheus", conflicts_with = "read_only")]
    pub yolo: bool,
    /// Only look, never change anything
    #[arg(long)]
    pub read_only: bool,
}

#[derive(Debug, Clone, Subcommand)]
pub enum McpCommand {
    /// List the servers
    List,
    /// Add a server, or change it: `kosmo mcp add docs https://…` or `kosmo mcp add files -- npx …`
    Add {
        name: String,
        /// For the project in this folder instead of for you everywhere
        #[arg(long)]
        project: bool,
        /// A variable for a command. `NAME=${OTHER}` takes it from your environment
        #[arg(short, long, value_name = "NAME=VALUE", value_parser = variable)]
        env: Vec<(String, String)>,
        /// A header for an address
        #[arg(short = 'H', long, value_name = "NAME: VALUE", value_parser = header)]
        header: Vec<(String, String)>,
        /// The address of the server, or the command that starts it
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true, value_name = "URL or COMMAND")]
        target: Vec<String>,
    },
    /// Remove a server
    Remove {
        name: String,
        /// From the project instead of from your own servers
        #[arg(long)]
        project: bool,
    },
    /// Connect to the servers and list their tools
    Tools { server: Option<String> },
    /// Log in to a server
    Login { server: String },
    /// Save a secret, to use as `${KOSMO_SECRET:NAME}` in a server's settings
    Secret {
        name: String,
        /// Forget it
        #[arg(long)]
        remove: bool,
    },
    /// Forget the login of a server
    Logout { server: String },
}

fn variable(text: &str) -> Result<(String, String), String> {
    let pair = text.split_once('=').filter(|(name, _)| !name.trim().is_empty());
    pair.map(|(name, value)| (name.trim().to_owned(), value.to_owned())).ok_or_else(|| "write NAME=VALUE".to_owned())
}

fn header(text: &str) -> Result<(String, String), String> {
    let pair = text.split_once(':').filter(|(name, _)| !name.trim().is_empty());
    pair.map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .ok_or_else(|| "write \"Name: value\"".to_owned())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// The answer
    #[default]
    Text,
    /// One JSON object at the end
    Json,
    /// One JSON object per line for everything that happens
    StreamJson,
}

impl Args {
    /// The arguments to start again with: for this session, or for a new one with this model.
    pub fn again(&self, session: Option<&str>, model: &str, effort: &str) -> Vec<String> {
        let mut again = Vec::new();
        let mut add = |name: &str, value: Option<String>| again.extend(value.map(|value| format!("--{name}={value}")));
        match session {
            Some(session) => add("session", Some(session.to_owned())),
            None => {
                add("model", Some(model.to_owned()));
                add("effort", Some(effort.to_owned()));
            }
        }
        add("max-turns", self.max_turns.map(|turns| turns.to_string()));
        add("budget", self.budget.map(|budget| budget.to_string()));
        add("system-prompt", self.system_prompt.clone());
        add("append-system-prompt", self.append_system_prompt.clone());
        let switches = [
            ("--no-session", self.no_session && session.is_none()),
            ("--yolo", self.yolo),
            ("--read-only", self.read_only),
            ("--inline", self.inline),
            ("--no-animation", self.no_animation),
        ];
        again.extend(switches.into_iter().filter(|(_, on)| *on).map(|(name, _)| name.to_owned()));
        again
    }

    /// Turns options of the PHP version into those of today, and explains it.
    pub fn modernize(&mut self) -> Result<Vec<String>, String> {
        let mut notices = Vec::new();
        match self.mode.as_deref() {
            None | Some("edit") => {}
            Some(mode @ ("plan" | "ask")) => {
                if self.yolo {
                    return Err(format!("--mode {mode} and --yolo don't go together."));
                }
                self.read_only = true;
                notices.push(format!("There are no modes any more; --mode {mode} now means --read-only."));
            }
            Some(mode) => return Err(format!("There is no mode {mode:?}.")),
        }
        match self.permission_mode.as_deref() {
            None => {}
            Some("prometheus") if self.read_only => {
                return Err("--permission-mode prometheus and --read-only don't go together.".to_owned());
            }
            Some("prometheus") => self.yolo = true,
            Some(mode @ ("guardian" | "argus")) => notices.push(format!(
                "There is no permission mode {mode:?} any more. KosmoKrator works freely inside the project's sandbox \
                 and asks before it leaves it."
            )),
            Some(mode) => return Err(format!("There is no permission mode {mode:?}.")),
        }
        self.plain |= self.renderer.as_deref() == Some("ansi");
        Ok(notices)
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn parse(arguments: &[&str]) -> (Args, Result<Vec<String>, String>) {
        let mut args = Args::parse_from([&["kosmo"], arguments].concat());
        let notices = args.modernize();
        (args, notices)
    }

    #[test]
    fn arguments_are_consistent() {
        Args::command().debug_assert();
        assert!(parse(&["--prometheus"]).0.yolo);
        assert!(Args::try_parse_from(["kosmo", "--yolo", "--read-only"]).is_err());
        assert!(matches!(parse(&["trust"]).0.command, Some(Command::Trust { revoke: false, .. })));
        assert_eq!(parse(&["fix it", "-c"]).0.prompt.unwrap(), "fix it");
    }

    #[test]
    fn starts_again_with_the_same_limits() {
        let first = parse(&["-c", "--budget=2.5", "--inline", "--append-system-prompt=--be brief", "--effort=low"]).0;
        let again = first.again(None, "z/glm-5.2", "max");
        let again = parse(&again.iter().map(String::as_str).collect::<Vec<_>>()).0;
        assert!(again.inline && !again.continue_last && again.session.is_none());
        assert_eq!((again.budget, again.model.as_deref()), (Some(2.5), Some("z/glm-5.2")));
        assert_eq!(again.append_system_prompt.as_deref(), Some("--be brief"));
        let again = first.again(Some("20261222-abc"), "z/glm-5.2", "max");
        assert!(again.contains(&"--session=20261222-abc".to_owned()) && !again.iter().any(|arg| arg.contains("model")));
    }

    #[test]
    fn old_options_keep_their_meaning() {
        let (args, notices) = parse(&["--mode", "plan", "--no-animation", "--renderer=ansi"]);
        assert!(args.read_only && args.plain && notices.unwrap().len() == 1);
        let (args, notices) = parse(&["--permission-mode", "prometheus", "--mode=edit"]);
        assert!(args.yolo && notices.unwrap().is_empty());
        assert!(!parse(&["--permission-mode", "argus"]).0.yolo);
        assert!(parse(&["--mode=plan", "--permission-mode=prometheus"]).1.is_err());
        assert!(parse(&["--mode=plan", "--yolo"]).1.is_err());
        assert!(parse(&["--mode=other"]).1.is_err());
    }
}
