//! The settings that can be changed in the interface, and how they get into the user's config file.

use std::{fs, path::Path};

use kosmo_llm::Effort;
use kosmo_login::files;
use serde_json::{Map, Value};

use crate::config::{self, Config};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// One of the known models.
    Model,
    Effort,
    /// A whole number between these.
    Count(u32, u32),
    Number(f64, f64),
    /// On or off, and which it is when it isn't set.
    Switch(bool),
    /// One of these; the first applies when it isn't set.
    Choice(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Setting {
    pub name: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    /// What applies when it isn't set, for people.
    pub default: &'static str,
    /// Applies right away and not only to the next session.
    pub now: bool,
}

const fn setting(
    group: &'static str,
    name: &'static str,
    label: &'static str,
    kind: Kind,
    default: &'static str,
    help: &'static str,
) -> Setting {
    Setting { name, group, label, help, kind, default, now: false }
}

const fn now(setting: Setting) -> Setting {
    Setting { now: true, ..setting }
}

pub const SETTINGS: &[Setting] = &[
    setting("Model", "agent.default_model", "Model", Kind::Model, "the first with a key", "The model of new sessions"),
    now(setting("Model", "agent.reasoning_effort", "Effort", Kind::Effort, "high", "How hard the model thinks")),
    setting(
        "Model",
        "agent.max_tokens",
        "Longest answer",
        Kind::Count(1_000, 1_000_000),
        "as long as the model can",
        "In tokens",
    ),
    setting("Model", "agent.temperature", "Temperature", Kind::Number(0.0, 2.0), "the model's own", "From 0 to 2"),
    setting(
        "Model",
        "agent.max_retries",
        "Retries",
        Kind::Count(1, 1000),
        "until it works",
        "How often a request that failed is sent again",
    ),
    setting(
        "Model",
        "context.compact_threshold",
        "Summarize at",
        Kind::Count(20, 95),
        "75",
        "How full the context gets, in percent, before the conversation is summarized",
    ),
    setting(
        "Swarm",
        "agent.subagent_concurrency",
        "Agents at once",
        Kind::Count(1, 100),
        "10",
        "How many agents work at the same time; the others wait",
    ),
    setting(
        "Swarm",
        "agent.subagent_max_depth",
        "Depth",
        Kind::Count(1, 10),
        "3",
        "How deep agents can start agents of their own",
    ),
    now(setting(
        "Swarm",
        "agent.subagent_model",
        "Model of agents",
        Kind::Model,
        "that of the session",
        "For agents the main agent starts, unless their role says otherwise",
    )),
    now(setting(
        "Swarm",
        "agent.subagent_depth2_model",
        "Model of their agents",
        Kind::Model,
        "that of the agents",
        "For agents that other agents start",
    )),
    now(setting(
        "Swarm",
        "agent.subagent_effort",
        "Effort of agents",
        Kind::Effort,
        "that of the session",
        "How hard the models of agents think",
    )),
    setting(
        "Swarm",
        "agent.subagent_worktrees",
        "Copies for writers",
        Kind::Switch(true),
        "on",
        "Agents that change files get a copy of the project, which is merged when they are done",
    ),
    setting(
        "Swarm",
        "agent.subagent_verify",
        "Check all work",
        Kind::Switch(false),
        "off",
        "Another agent checks the work of every agent before it is merged",
    ),
    setting(
        "Permissions",
        "permissions.network",
        "Network for commands",
        Kind::Switch(false),
        "off",
        "Commands in the sandbox can use the network without asking",
    ),
    now(setting(
        "Look",
        "ui.theme",
        "Colours",
        Kind::Choice(&["auto", "dark", "light"]),
        "auto",
        "Auto asks the terminal",
    )),
    now(setting("Look", "ui.motion", "Motion", Kind::Switch(true), "on", "Whether things may move")),
    setting("Look", "ui.intro", "Intro", Kind::Switch(true), "on", "The logo at the start of a session"),
    now(setting(
        "Look",
        "ui.bell",
        "Bell",
        Kind::Switch(true),
        "on",
        "Rings when an answer is done or a question waits while you are in another window",
    )),
    setting(
        "Look",
        "ui.fullscreen",
        "Full screen",
        Kind::Switch(true),
        "on",
        "Off leaves the conversation in the terminal's own scrollback",
    ),
    setting(
        "Look",
        "ui.update_check",
        "News of updates",
        Kind::Switch(true),
        "on",
        "Looks once a day for a new version",
    ),
];

impl Setting {
    /// The value that is set, as people write it.
    pub fn value(&self, config: &Config) -> Option<String> {
        match self.kind {
            Kind::Switch(_) => config.switch(self.name).map(|on| if on { "on" } else { "off" }.to_owned()),
            Kind::Model => {
                let model = config.text(self.name)?;
                let provider = config.text(&self.provider_name());
                Some(provider.map_or_else(|| model.clone(), |provider| format!("{provider}/{model}")))
            }
            _ => config.text(self.name),
        }
    }

    fn provider_name(&self) -> String {
        self.name.replace("_model", "_provider")
    }

    /// The names of the values, when there are only a few.
    pub fn options(&self) -> Vec<&'static str> {
        match self.kind {
            Kind::Effort => Effort::ALL.iter().map(|effort| effort.as_str()).collect(),
            Kind::Switch(_) => vec!["on", "off"],
            Kind::Choice(options) => options.to_vec(),
            _ => Vec::new(),
        }
    }

    /// What has to be written in the config file for this value; nothing goes back to the default.
    pub fn changes(&self, text: &str) -> Result<Vec<(String, Option<Value>)>, String> {
        let text = text.trim();
        let name = self.name.to_owned();
        if let Kind::Model = self.kind {
            let (provider, model) = match text.split_once('/') {
                Some((provider, model)) => (Some(provider.into()), Some(model.into())),
                None if text.is_empty() => (None, None),
                None => return Err("Give the model as provider/model.".to_owned()),
            };
            return Ok(vec![(self.provider_name(), provider), (name, model)]);
        }
        if text.is_empty() {
            return Ok(vec![(name, None)]);
        }
        let value = match self.kind {
            Kind::Count(least, most) => {
                let number = text.parse::<u32>().ok().filter(|number| (least..=most).contains(number));
                number.ok_or_else(|| format!("Give a whole number from {least} to {most}."))?.into()
            }
            Kind::Number(least, most) => {
                let number = text.parse::<f64>().ok().filter(|number| (least..=most).contains(number));
                number.ok_or_else(|| format!("Give a number from {least} to {most}."))?.into()
            }
            Kind::Switch(_) => match text {
                "on" => true.into(),
                "off" => false.into(),
                _ => return Err("Say on or off.".to_owned()),
            },
            _ if self.options().contains(&text) => text.into(),
            _ => return Err(format!("Choose one of {}.", self.options().join(", "))),
        };
        Ok(vec![(name, Some(value))])
    }
}

/// Writes changes to the user's config file. Everything else in it stays as it is, comments included, unless it is
/// written in a way that this can't change; then the old file is kept beside it.
pub fn save(user_folder: &Path, changes: &[(String, Option<Value>)]) -> Result<(), String> {
    let path = config::user_file(user_folder);
    let failed = |error: std::io::Error| format!("Can't save {}: {error}.", path.display());
    let before = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(failed(error)),
    };
    let read = |text: &str| config::parse(&path, text.as_bytes());
    let mut wanted = read(&before)?;
    for (name, value) in changes {
        set(&mut wanted, name, value.clone());
    }

    let mut text = Some(before.clone());
    for (name, value) in changes {
        text = text.and_then(|text| edit(&text, name, value.as_ref()));
    }
    let good = text.filter(|text| read(text).is_ok_and(|values| tidy(values) == tidy(wanted.clone())));
    let text = match good {
        Some(text) => text,
        None => {
            files::replace(&path.with_extension("yaml.bak"), before.as_bytes()).map_err(failed)?;
            serde_saphyr::to_string(&wanted).map_err(|error| error.to_string())?
        }
    };
    files::replace(&path, text.as_bytes()).map_err(failed)
}

fn set(values: &mut Value, name: &str, value: Option<Value>) {
    let (first, rest) = name.split_once('.').map_or((name, None), |(first, rest)| (first, Some(rest)));
    if !values.is_object() {
        *values = Value::Object(Map::new());
    }
    let Some(values) = values.as_object_mut() else { return };
    match (rest, value) {
        (Some(rest), value) => set(values.entry(first).or_insert(Value::Null), rest, value),
        (None, Some(value)) => drop(values.insert(first.to_owned(), value)),
        (None, None) => drop(values.remove(first)),
    }
}

/// Without names that have nothing in them, which mean nothing.
fn tidy(value: Value) -> Value {
    match value {
        Value::Object(values) => {
            let values = values.into_iter().map(|(name, value)| (name, tidy(value)));
            Value::Object(values.filter(|(_, value)| !value.is_null() && *value != serde_json::json!({})).collect())
        }
        value => value,
    }
}

/// A line of the form `name: rest`.
struct Entry<'a> {
    indent: usize,
    name: &'a str,
    rest: &'a str,
}

fn entry(line: &str) -> Option<Entry<'_>> {
    let text = line.trim_start_matches(' ');
    if text.is_empty() || text.starts_with(['#', '-', '\t', '{', '[']) {
        return None;
    }
    let colon = text.find(": ").or_else(|| text.ends_with(':').then(|| text.len() - 1))?;
    let name = text[..colon].trim_end().trim_matches(['"', '\'']);
    Some(Entry { indent: line.len() - text.len(), name, rest: text[colon + 1..].trim() })
}

fn is_blank(line: &str) -> bool {
    let line = line.trim();
    line.is_empty() || line.starts_with('#')
}

/// Changes one value in YAML text that is written in the usual way, line by line. `None` when it isn't.
fn edit(text: &str, name: &str, value: Option<&Value>) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut parts: Vec<&str> = name.split('.').collect();
    // Older files have everything under a name of its own.
    let old = ["kosmo", "kosmokrator"].into_iter().find(|old| {
        lines.iter().any(|line| entry(line).is_some_and(|e| e.indent == 0 && e.rest.is_empty() && e.name == *old))
    });
    parts.splice(0..0, old);

    let (mut start, mut end, mut indent) = (0, lines.len(), 0);
    let mut parts = parts.into_iter().peekable();
    while let Some(part) = parts.next() {
        let first = (start..end).find_map(|at| entry(&lines[at]));
        if let Some(first) = &first {
            indent = first.indent;
        } else if (start..end).any(|at| !is_blank(&lines[at])) {
            return None;
        }
        let place = (start..end).find(|at| entry(&lines[*at]).is_some_and(|e| e.indent == indent && e.name == part));
        let Some(place) = place else {
            let value = value?;
            let mut last = end;
            while last > start && is_blank(&lines[last - 1]) {
                last -= 1;
            }
            let mut new = vec![part];
            new.extend(parts);
            for (depth, part) in new.iter().enumerate() {
                let value = if depth + 1 == new.len() { format!(" {}", write(value)?) } else { String::new() };
                lines.insert(last + depth, format!("{}{part}:{value}", " ".repeat(indent + 2 * depth)));
            }
            return Some(lines.join("\n") + "\n");
        };
        let belongs = |line: &String| is_blank(line) || line.len() - line.trim_start_matches(' ').len() > indent;
        let mut after = place + 1;
        while after < end && belongs(&lines[after]) {
            after += 1;
        }
        // Blank lines and comments before the next name belong to that.
        while after > place + 1 && is_blank(&lines[after - 1]) {
            after -= 1;
        }
        let rest = entry(&lines[place])?.rest.to_owned();
        if parts.peek().is_some() {
            if !rest.is_empty() && !rest.starts_with('#') {
                return None;
            }
            (start, end, indent) = (place + 1, after, indent + 2);
            continue;
        }
        let comment = rest
            .find(" #")
            .map(|at| rest[at..].to_owned())
            .or_else(|| rest.starts_with('#').then(|| format!(" {rest}")));
        let new = match value {
            Some(value) => {
                vec![format!("{}{part}: {}{}", " ".repeat(indent), write(value)?, comment.unwrap_or_default())]
            }
            None => Vec::new(),
        };
        lines.splice(place..after, new);
        return Some(lines.join("\n") + "\n");
    }
    None
}

fn write(value: &Value) -> Option<String> {
    let plain = |text: &str| {
        text.starts_with(|c: char| c.is_ascii_alphabetic())
            && text.chars().all(|c| c.is_ascii_alphanumeric() || "_-./".contains(c))
            && !["on", "off", "yes", "no", "true", "false", "null", "y", "n"].contains(&text.to_lowercase().as_str())
    };
    match value {
        Value::String(text) if plain(text) => Some(text.clone()),
        Value::Null | Value::Object(_) => None,
        value => Some(value.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const FILE: &str = "\
# Mine
agent:
  default_model: glm-5.2 # fast
  max_retries: 3

  # Swarm
  subagent_concurrency: 4

tools:
  blocked_paths:
    - '*.secret'
";

    fn change(text: &str, name: &str, value: Option<Value>) -> String {
        edit(text, name, value.as_ref()).unwrap()
    }

    #[test]
    fn everything_else_in_the_file_stays() {
        let text = change(FILE, "agent.default_model", Some(json!("gpt-6.2")));
        assert_eq!(text, FILE.replace("glm-5.2 #", "gpt-6.2 #"));
        assert_eq!(change(FILE, "agent.max_retries", None), FILE.replace("  max_retries: 3\n", ""));
        let text = change(FILE, "agent.temperature", Some(json!(0.5)));
        assert_eq!(text, FILE.replace("concurrency: 4\n", "concurrency: 4\n  temperature: 0.5\n"));
        let text = change(FILE, "tools.blocked_paths", Some(json!(["a", "b"])));
        assert!(text.ends_with("tools:\n  blocked_paths: [\"a\",\"b\"]\n"), "{text}");
        assert!(change(FILE, "ui.theme", Some(json!("on"))).ends_with("secret'\nui:\n  theme: \"on\"\n"));
        assert_eq!(change("", "a.b", Some(json!(true))), "a:\n  b: true\n");
        assert_eq!(change("kosmo:\n    a: 1\n", "a", Some(json!(2))), "kosmo:\n    a: 2\n");
        assert_eq!(edit("agent: {a: 1}\n", "agent.a", Some(&json!(2))), None);
    }

    #[test]
    fn files_are_changed_or_written_anew() {
        let folder = tempfile::tempdir().unwrap();
        let user = folder.path().join(".kosmo");
        let file = user.join("config.yaml");
        let effort = SETTINGS.iter().find(|setting| setting.name == "agent.reasoning_effort").unwrap();
        save(&user, &effort.changes("max").unwrap()).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "agent:\n  reasoning_effort: max\n");

        fs::write(&file, "agent: {reasoning_effort: low, max_tokens: 5000}\nui: {theme: dark}").unwrap();
        save(&user, &effort.changes("high").unwrap()).unwrap();
        let values = config::parse(&file, &fs::read(&file).unwrap()).unwrap();
        let wanted = json!({"agent": {"reasoning_effort": "high", "max_tokens": 5000}, "ui": {"theme": "dark"}});
        assert_eq!(values, wanted);
        assert!(fs::read_to_string(user.join("config.yaml.bak")).unwrap().contains("low"));

        fs::write(&file, "a: [1").unwrap();
        assert!(save(&user, &effort.changes("high").unwrap()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "a: [1");
    }

    #[test]
    fn values_are_checked() {
        let find = |name: &str| SETTINGS.iter().find(|setting| setting.name == name).unwrap();
        assert!(find("agent.max_retries").changes("0").is_err());
        assert!(find("agent.temperature").changes("hot").is_err());
        assert_eq!(find("ui.motion").changes("off").unwrap(), [("ui.motion".into(), Some(json!(false)))]);
        let model = find("agent.subagent_depth2_model").changes("openrouter/z-ai/glm").unwrap();
        let wanted = |name: &str, value: &str| (name.to_owned(), Some(json!(value)));
        let provider = wanted("agent.subagent_depth2_provider", "openrouter");
        assert_eq!(model, [provider, wanted("agent.subagent_depth2_model", "z-ai/glm")]);
        for setting in SETTINGS {
            assert!(setting.changes("").unwrap().iter().all(|(_, value)| value.is_none()));
            assert!(!setting.help.is_empty() && !setting.default.is_empty());
        }
    }
}
