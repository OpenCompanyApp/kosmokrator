use clap::{Parser, ValueEnum};
use kosmo_llm::Effort;

/// A coding agent for the terminal.
#[derive(Debug, Parser)]
#[command(name = "kosmo", version)]
pub struct Args {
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
    #[arg(long, default_value = "high")]
    pub effort: Effort,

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

/// What the agent may do without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    Project,
    Prometheus,
}

impl Args {
    pub fn access(&self) -> Access {
        match (self.read_only, self.yolo) {
            (true, _) => Access::ReadOnly,
            (_, true) => Access::Prometheus,
            _ => Access::Project,
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn arguments_are_consistent() {
        Args::command().debug_assert();
        assert_eq!(Args::parse_from(["kosmo", "--prometheus"]).access(), Access::Prometheus);
        assert!(Args::try_parse_from(["kosmo", "--yolo", "--read-only"]).is_err());
    }
}
