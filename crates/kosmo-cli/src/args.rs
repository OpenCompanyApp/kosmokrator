use clap::{Parser, Subcommand, ValueEnum};
use kosmo_llm::Effort;

/// A coding agent for the terminal.
#[derive(Debug, Parser)]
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

    // Options of the PHP version. They still work, so that scripts keep running.
    #[arg(long, hide = true)]
    mode: Option<String>,
    #[arg(long, hide = true)]
    permission_mode: Option<String>,
    #[arg(long, hide = true)]
    renderer: Option<String>,
    #[arg(long, hide = true)]
    no_animation: bool,
}

fn dollars(text: &str) -> Result<f64, String> {
    let amount = text.trim_start_matches('$').parse().ok().filter(|amount: &f64| amount.is_finite() && *amount > 0.0);
    amount.ok_or_else(|| "give an amount above 0, such as 2.50".to_owned())
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Use all settings from this project's config files, after you reviewed them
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
    fn old_options_keep_their_meaning() {
        let (args, notices) = parse(&["--mode", "plan", "--no-animation", "--renderer=ansi"]);
        assert!(args.read_only && notices.unwrap().len() == 1);
        let (args, notices) = parse(&["--permission-mode", "prometheus", "--mode=edit"]);
        assert!(args.yolo && notices.unwrap().is_empty());
        assert!(!parse(&["--permission-mode", "argus"]).0.yolo);
        assert!(parse(&["--mode=plan", "--permission-mode=prometheus"]).1.is_err());
        assert!(parse(&["--mode=plan", "--yolo"]).1.is_err());
        assert!(parse(&["--mode=other"]).1.is_err());
    }
}
