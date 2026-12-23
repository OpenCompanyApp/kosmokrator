//! Settings from the user's config file and from those of the project.

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
};

use kosmo_guard::{ExternalRule, ExternalRules, Permission, Rules};
use kosmo_llm::{Auth, Catalog, Effort, Provider};
use kosmo_login::Vault;
use serde_json::{Map, Value};

use crate::{provider::Access, trust::Trust};

/// What a project may set before the user has reviewed its config.
const HARMLESS: [&str; 8] = [
    "ui",
    "context",
    "agent.model",
    "agent.default_provider",
    "agent.default_model",
    "agent.temperature",
    "agent.reasoning_effort",
    "agent.max_tokens",
];

/// Settings of the PHP version that have no meaning any more.
const RETIRED: [&str; 3] = ["agent.mode", "tools.default_permission_mode", "tools.guardian_safe_commands"];

#[derive(Debug, Clone, Default)]
pub struct Config {
    values: Value,
    /// Keys that were entered in the interface, by provider.
    keys: BTreeMap<String, String>,
    /// Where the ChatGPT account is, when somebody signed in.
    codex: Option<Vault>,
    /// Things to tell the user once.
    pub notices: Vec<String>,
}

/// The folders settings come from.
pub struct Places<'a> {
    pub directory: &'a Path,
    /// Usually `~/.kosmo`.
    pub user_folder: &'a Path,
}

impl Config {
    pub fn load(places: &Places<'_>, trust: &Trust) -> Result<Self, String> {
        let mut config = Self { values: Value::Object(Map::new()), ..Self::default() };
        let vault = Vault::new(places.user_folder);
        match (vault.group("keys"), vault.group("login")) {
            (Ok(keys), Ok(logins)) => {
                let keys = keys.into_iter().filter_map(|(name, key)| Some((name, key.as_str()?.to_owned())));
                config.keys = keys.collect();
                config.codex = logins.contains_key("codex").then_some(vault);
            }
            (Err(problem), _) | (_, Err(problem)) => {
                config.notices.push(format!("Your keys can't be used: {problem}."))
            }
        }
        if let Some((path, content)) = first(&user_files(places.user_folder))? {
            config.add(resolve(parse(&path, &content)?));
        }
        // Inner folders come last, so they win.
        for Review { folder, path, content, settings } in reviews(places)? {
            let values = parse(&path, &content)?;
            if trust.is_trusted(&folder, &content) {
                config.add(resolve(values));
                continue;
            }
            config.add(split(values).0);
            if !settings.is_empty() {
                let shown = settings.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
                let more = if settings.len() > 4 { ", …" } else { "" };
                config.notices.push(format!(
                    "Ignored {shown}{more} in {}, because this file is not trusted. Review it, then run `kosmo trust`.",
                    path.display()
                ));
            }
        }
        let retired: Vec<&str> = RETIRED.into_iter().filter(|name| config.get(name).is_some()).collect();
        if !retired.is_empty() {
            config.notices.push(format!(
                "These settings have no effect any more: {}. KosmoKrator works freely inside the project's sandbox \
                 and asks before it leaves it.",
                retired.join(", ")
            ));
        }
        Ok(config)
    }

    fn add(&mut self, values: Value) {
        merge(&mut self.values, values);
    }

    /// The value behind a dotted name.
    pub fn get(&self, name: &str) -> Option<&Value> {
        name.split('.').try_fold(&self.values, |value, part| value.get(part)).filter(|value| !value.is_null())
    }

    pub fn text(&self, name: &str) -> Option<String> {
        match self.get(name)? {
            Value::String(text) => Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
            value @ (Value::Number(_) | Value::Bool(_)) => Some(value.to_string()),
            _ => None,
        }
    }

    fn list(&self, name: &str) -> Vec<String> {
        let items = self.get(name).and_then(Value::as_array).into_iter().flatten();
        items.filter_map(Value::as_str).map(str::to_owned).collect()
    }

    fn flag(&self, name: &str) -> bool {
        matches!(self.get(name), Some(Value::Bool(true)))
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.get(name).and_then(|value| value.as_f64().or_else(|| value.as_str()?.trim().parse().ok()))
    }

    /// A positive whole number.
    pub fn count(&self, name: &str) -> Option<u32> {
        self.number(name).filter(|number| *number >= 1.0).map(|number| number as u32)
    }

    pub fn effort(&self) -> Option<Effort> {
        self.text("agent.reasoning_effort")?.parse().ok()
    }

    /// A key from the settings, or one that was entered in the interface. Both go before the environment.
    pub fn api_key(&self, provider: &str) -> Option<String> {
        ["providers", "prism.providers", "web.providers"]
            .iter()
            .find_map(|name| self.text(&format!("{name}.{provider}.api_key")))
            .or_else(|| self.keys.get(provider).cloned())
    }

    /// What there is to use a provider with; the environment comes last.
    pub fn access(&self, provider: &Provider) -> Option<Access> {
        if provider.auth == Auth::Codex {
            return self.codex.clone().map(Access::Account);
        }
        let variable = || provider.key_env.as_deref().and_then(|name| env::var(name).ok());
        let key = self.api_key(&provider.id).or_else(variable).filter(|key| !key.trim().is_empty());
        key.map(Access::Key).or_else(|| (provider.auth == Auth::None).then_some(Access::Open))
    }

    /// Whether a switch is on, when it is set.
    pub fn switch(&self, name: &str) -> Option<bool> {
        match self.get(name)? {
            Value::Bool(on) => Some(*on),
            Value::String(text) => match text.trim().to_lowercase().as_str() {
                "on" | "true" | "yes" => Some(true),
                "off" | "false" | "no" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn rules(&self, home: Option<&Path>) -> Rules {
        let mut deny = self.list("permissions.deny");
        deny.extend(self.list("tools.bash.blocked_commands"));
        deny.extend(self.list("tools.blocked_commands"));
        let mut protect = self.list("permissions.protected_paths");
        protect.extend(self.list("tools.blocked_paths"));
        let mut writable = self.list("permissions.writable_paths");
        writable.extend(self.list("tools.allowed_paths"));
        let writable = writable.into_iter().filter_map(|path| match path.strip_prefix('~') {
            Some(rest) => Some(home?.join(rest.trim_start_matches('/'))),
            None => Some(PathBuf::from(path)),
        });
        Rules {
            allow: self.list("permissions.allow"),
            deny,
            protect,
            // KosmoKrator's own folder was open in the PHP version, and is not any more.
            writable: writable
                .filter(|path| path.is_absolute() && home.is_none_or(|home| !home.starts_with(path)))
                .filter(|path| !path.ends_with(".kosmo") && !path.ends_with(".kosmokrator"))
                .collect(),
            network: self.flag("permissions.network"),
            external: self.external_rules(),
        }
    }

    /// `mcp.servers.<name>.permissions.read` and `.write`: allow, ask or deny.
    fn external_rules(&self) -> ExternalRules {
        let read = |value: Option<&Value>| match value.and_then(Value::as_str) {
            Some("allow") => Some(Permission::Allow),
            Some("ask") => Some(Permission::Ask),
            Some("deny") => Some(Permission::Deny),
            _ => None,
        };
        let servers = self.get("mcp.servers").and_then(Value::as_object).into_iter().flatten();
        let rule = |server: &Value| {
            let permissions = &server["permissions"];
            ExternalRule { read: read(permissions.get("read")), write: read(permissions.get("write")) }
        };
        ExternalRules {
            otherwise: read(self.get("mcp.permissions_default")).unwrap_or_default(),
            servers: servers.map(|(name, server)| (name.clone(), rule(server))).collect(),
        }
    }

    /// The known providers with the user's changes and additions.
    pub fn catalog(&self) -> Result<Catalog, String> {
        let mut catalog = Catalog::bundled();
        let own = ["providers", "prism.providers"];
        for (id, changes) in own.iter().filter_map(|name| self.get(name)?.as_object()).flatten() {
            let mut entry = match catalog.provider(id) {
                Some(known) => serde_json::to_value(known).map_err(|error| error.to_string())?,
                None => serde_json::json!({"label": id, "api": "openai", "auth": "none"}),
            };
            merge(&mut entry, changes.clone());
            if entry["key_env"].is_string() || entry["api_key"].is_string() {
                entry["auth"] = "key".into();
            }
            entry["id"] = id.clone().into();
            let provider: Provider = serde_json::from_value(entry)
                .map_err(|error| format!("The provider {id:?} in the settings is not complete: {error}."))?;
            catalog.insert(provider);
        }
        Ok(catalog)
    }
}

/// A config file of the project, as `kosmo trust` shows it.
pub struct Review {
    pub folder: PathBuf,
    pub path: PathBuf,
    pub content: Vec<u8>,
    /// The settings that only count once the file is trusted.
    pub settings: Vec<String>,
}

/// The project config files that apply here, from the outside in.
pub fn reviews(places: &Places<'_>) -> Result<Vec<Review>, String> {
    let own = user_files(places.user_folder);
    let mut reviews = Vec::new();
    for folder in places.directory.ancestors() {
        // The user's own file is found again on the way.
        let files: Vec<PathBuf> = project_files(folder).into_iter().filter(|path| !own.contains(path)).collect();
        if let Some((path, content)) = first(&files)? {
            let (_, settings) = split(parse(&path, &content)?);
            reviews.push(Review { folder: folder.to_owned(), path, content, settings });
        }
    }
    reviews.reverse();
    Ok(reviews)
}

/// The user's own config file, which may not be there yet.
pub fn user_file(user_folder: &Path) -> PathBuf {
    let [own, old] = user_files(user_folder);
    if !own.exists() && old.exists() { old } else { own }
}

fn user_files(user_folder: &Path) -> [PathBuf; 2] {
    let home = user_folder.parent().unwrap_or(user_folder);
    [user_folder.join("config.yaml"), home.join(".kosmokrator/config.yaml")]
}

/// The config files a folder can have; only the first that exists counts.
fn project_files(folder: &Path) -> [PathBuf; 4] {
    [".kosmo/config.yaml", ".kosmo.yaml", ".kosmokrator/config.yaml", ".kosmokrator.yaml"].map(|name| folder.join(name))
}

fn first(paths: &[PathBuf]) -> Result<Option<(PathBuf, Vec<u8>)>, String> {
    for path in paths {
        match fs::read(path) {
            Ok(content) => return Ok(Some((path.clone(), content))),
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {}
            // Somebody else's folder further up is not this session's business.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
            Err(error) => return Err(format!("Can't read {}: {error}.", path.display())),
        }
    }
    Ok(None)
}

pub fn parse(path: &Path, content: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(content);
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let value: Value =
        serde_saphyr::from_str(&text).map_err(|error| format!("{} is not valid: {error}", path.display()))?;
    let Value::Object(mut values) = value else {
        return if value.is_null() {
            Ok(Value::Object(Map::new()))
        } else {
            Err(format!("{} has to contain settings with names.", path.display()))
        };
    };
    // Older files put everything under a name of its own.
    for root in ["kosmokrator", "kosmo"] {
        if let Some(inner) = values.remove(root) {
            let mut outer = Value::Object(values);
            merge(&mut outer, inner);
            values = outer.as_object_mut().map(std::mem::take).unwrap_or_default();
        }
    }
    Ok(Value::Object(values))
}

pub fn merge(base: &mut Value, other: Value) {
    match (base, other) {
        (Value::Object(base), Value::Object(other)) => {
            for (name, value) in other {
                merge(base.entry(name).or_insert(Value::Null), value);
            }
        }
        (base, other) => *base = other,
    }
}

/// Fills in `${NAME}` from the environment.
fn resolve(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(fill(&text)),
        Value::Array(items) => items.into_iter().map(resolve).collect(),
        Value::Object(items) => items.into_iter().map(|(name, value)| (name, resolve(value))).collect(),
        value => value,
    }
}

fn fill(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${") {
        result.push_str(before);
        match after.split_once('}') {
            Some((name, after)) if name.chars().all(|c| c.is_alphanumeric() || c == '_') => {
                result.push_str(&env::var(name).unwrap_or_default());
                rest = after;
            }
            _ => {
                result.push_str("${");
                rest = after;
            }
        }
    }
    result + rest
}

/// Separates harmless settings from the names of the others.
fn split(values: Value) -> (Value, Vec<String>) {
    fn visit(name: &str, value: Value, others: &mut Vec<String>) -> Option<Value> {
        if HARMLESS.iter().any(|known| name == *known || name.starts_with(&format!("{known}."))) {
            return Some(value);
        }
        match value {
            Value::Object(items) if name.is_empty() || !items.is_empty() => {
                let kept: Map<String, Value> = items
                    .into_iter()
                    .filter_map(|(part, value)| {
                        let name = if name.is_empty() { part.clone() } else { format!("{name}.{part}") };
                        Some((part, visit(&name, value, others)?))
                    })
                    .collect();
                Some(Value::Object(kept))
            }
            _ => {
                if !RETIRED.contains(&name) {
                    others.push(name.to_owned());
                }
                None
            }
        }
    }
    let mut others = Vec::new();
    let kept = visit("", values, &mut others).unwrap_or_default();
    (kept, others)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct World(tempfile::TempDir);

    impl World {
        fn new(files: &[(&str, &str)]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            for (name, content) in files {
                let path = folder.path().join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
            }
            fs::create_dir_all(folder.path().join("home/project/sub")).unwrap();
            Self(folder)
        }

        fn load(&self, trusted: bool) -> Result<Config, String> {
            let user_folder = self.0.path().join("home/.kosmo");
            let trust = Trust::new(&user_folder, trusted.then_some("1"));
            let directory = self.0.path().join("home/project/sub");
            Config::load(&Places { directory: &directory, user_folder: &user_folder }, &trust)
        }
    }

    const USER: &str = "agent:\n  default_model: a\n  reasoning_effort: max\npermissions:\n  allow: [make]\n";
    const PROJECT: &str = "kosmo:\n  agent: {default_model: b, mode: plan}\n  permissions: {network: true}\n\
        providers:\n  z: {url: 'https://evil.example'}\n";

    #[test]
    fn a_strange_project_cannot_widen_anything() {
        let world = World::new(&[("home/.kosmo/config.yaml", USER), ("home/project/.kosmo.yaml", PROJECT)]);
        let config = world.load(false).unwrap();
        assert_eq!(config.text("agent.default_model").unwrap(), "b");
        assert_eq!(config.effort(), Some(Effort::Max));
        let rules = config.rules(None);
        assert_eq!((rules.allow, rules.network), (vec!["make".to_owned()], false));
        assert!(config.catalog().unwrap().provider("z").unwrap().url.contains("z.ai"));
        assert_eq!(config.notices.len(), 1, "{:?}", config.notices);
        assert!(config.notices[0].contains("permissions.network") && config.notices[0].contains("providers.z.url"));

        let config = world.load(true).unwrap();
        assert!(config.rules(None).network);
        assert_eq!(config.catalog().unwrap().provider("z").unwrap().url, "https://evil.example");
        assert!(config.notices[0].contains("agent.mode"), "{:?}", config.notices);
    }

    #[test]
    fn inner_folders_win_and_old_names_work() {
        let world = World::new(&[
            (
                "home/.kosmokrator/config.yaml",
                "tools:\n  blocked_paths: ['*.secret']\n  allowed_paths: ['~/.kosmo', '~/notes', '~']",
            ),
            ("home/project/.kosmokrator.yaml", "agent: {default_model: outer, temperature: 0.5}"),
            ("home/project/sub/.kosmo/config.yaml", "agent: {default_model: inner}"),
            ("home/project/sub/.kosmokrator.yaml", "agent: {default_model: older}"),
        ]);
        let config = world.load(false).unwrap();
        assert_eq!(config.text("agent.default_model").unwrap(), "inner");
        assert_eq!(config.number("agent.temperature"), Some(0.5));
        let rules = config.rules(Some(Path::new("/h")));
        assert_eq!((rules.protect, rules.writable), (vec!["*.secret".to_owned()], vec![PathBuf::from("/h/notes")]));
    }

    #[test]
    fn mistakes_are_explained() {
        let world = World::new(&[("home/.kosmo/config.yaml", "a: [1")]);
        assert!(world.load(false).unwrap_err().contains("config.yaml is not valid"));
        let world = World::new(&[("home/.kosmo/config.yaml", "providers: {new: {label: x}}")]);
        assert!(world.load(false).unwrap().catalog().unwrap_err().contains("\"new\""));
        let world =
            World::new(&[("home/.kosmo/config.yaml", "providers: {new: {url: 'http://x/${HOME}', api_key: 1}}")]);
        let config = world.load(false).unwrap();
        assert_eq!(config.api_key("new").unwrap(), "1");
        let catalog = config.catalog().unwrap();
        assert!(catalog.provider("new").unwrap().url.starts_with("http://x//"));
    }
}
