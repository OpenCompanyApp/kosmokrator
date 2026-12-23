//! What can be typed after a slash.

pub struct Command {
    pub name: &'static str,
    pub other_names: &'static [&'static str],
    /// What can come after it.
    pub words: &'static str,
    pub help: &'static str,
}

const fn command(
    name: &'static str,
    other_names: &'static [&'static str],
    words: &'static str,
    help: &'static str,
) -> Command {
    Command { name, other_names, words, help }
}

pub const COMMANDS: &[Command] = &[
    command("help", &["keys"], "", "Commands and keys"),
    command("new", &["clear"], "", "Start a new session"),
    command("resume", &["sessions"], "", "Go on with an earlier session"),
    command("model", &["models"], "", "Choose the model of this session"),
    command("effort", &["thinking"], "", "Choose how hard the model thinks"),
    command("agents", &["swarm", "dashboard"], "", "All agents, what they do, and control over them"),
    command("stop", &[], "[agent]", "Stop one agent, or all of them"),
    command("goal", &[], "[what to reach]", "Let the agent work until a goal is reached; alone, it drops the goal"),
    command("compact", &["summarize"], "", "Summarize the conversation to make room"),
    command("memories", &["memory"], "", "What is remembered about you and this project"),
    command("settings", &["config"], "", "Change settings"),
    command("setup", &["login", "key"], "", "Enter the key of a provider, or sign in with ChatGPT"),
    command("mcp", &["servers"], "", "MCP servers, their tools and logins"),
    command("prometheus", &["yolo"], "", "Work without asking for permission, or ask again"),
    command("usage", &["cost"], "", "Tokens and cost of this session"),
    command("copy", &[], "", "Copy the last answer"),
    command("editor", &["edit"], "", "Write in your own editor"),
    command("trust", &[], "", "Review and use this project's config files and MCP servers"),
    command("theogony", &["intro"], "", "How the cosmos came to be"),
    command("quit", &["exit", "q"], "", "Leave"),
];

pub fn find(name: &str) -> Option<&'static Command> {
    let by_name = COMMANDS.iter().find(|command| command.name == name);
    by_name.or_else(|| COMMANDS.iter().find(|command| command.other_names.contains(&name)))
}

const KEYS: &[(&str, &str)] = &[
    ("Enter", "Send. While the agent works, it reads this before its next step"),
    ("Shift+Enter, Alt+Enter, Ctrl+J", "New line"),
    ("Esc", "Close what is open, go back to the main agent, or interrupt"),
    ("Ctrl+C", "Clear the text, interrupt, and twice to leave"),
    ("↑ ↓", "Earlier texts"),
    ("Ctrl+P", "Everything there is"),
    ("Ctrl+S", "The swarm"),
    ("Ctrl+O", "Show everything in full, or not any more"),
    ("Ctrl+G", "Write in your own editor"),
    ("Page up, Page down, mouse wheel", "Scroll"),
    ("Ctrl+End", "Back to the end"),
    ("Ctrl+L", "Draw the screen again"),
    ("Ctrl+Z", "Stop until `fg`"),
];

/// Commands and keys, in Markdown.
pub fn help() -> String {
    let mut text = String::from("Say what you want in your own words, or use one of these.\n\n");
    for command in COMMANDS {
        let words = if command.words.is_empty() { String::new() } else { format!(" {}", command.words) };
        text += &format!("- `/{}{words}` {}\n", command.name, command.help);
    }
    text += "\nA `:` starts a recipe, a way to work that is written down, such as `:review`. A `@` finds a file.\n\n\
        ## Keys\n\n";
    for (keys, what) in KEYS {
        text += &format!("- **{keys}** {what}\n");
    }
    text + "\nHold Shift to select text with the mouse, as most terminals want it.\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_means_one_command() {
        let mut names: Vec<&str> =
            COMMANDS.iter().flat_map(|command| command.other_names.iter().chain([&command.name])).copied().collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
        assert_eq!(find("yolo").unwrap().name, "prometheus");
        assert!(help().contains("`/goal [what to reach]`"));
    }
}
