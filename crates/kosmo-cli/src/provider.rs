use std::sync::Arc;

use async_trait::async_trait;
use kosmo_llm::{
    Auth, Catalog, Completion, Delta, HttpLlm, LlmClient, LlmError, LlmRequest, Login, Model, Pass, Provider,
};
use kosmo_login::{LoginError, Vault, codex::Codex};
use kosmo_net::HttpClient;

const DEFAULT: &str = "z";

#[derive(Debug, Clone)]
pub struct Choice {
    pub provider: Provider,
    pub model: Arc<Model>,
    access: Option<Access>,
}

/// What lets the user in at a provider.
#[derive(Debug, Clone)]
pub enum Access {
    /// Anyone can use it.
    Open,
    Key(String),
    /// The account whose tokens are in this vault.
    Account(Vault),
}

/// What was asked for on the command line, and what applies otherwise.
#[derive(Debug, Default, Clone, Copy)]
pub struct Wanted<'a> {
    pub provider: Option<&'a str>,
    pub model: Option<&'a str>,
    pub default_provider: Option<&'a str>,
    pub default_model: Option<&'a str>,
}

impl Choice {
    /// Names the choice so that `choose` finds it again.
    pub fn id(&self) -> String {
        format!("{}/{}", self.provider.id, self.model.id)
    }

    /// Whether nothing is missing to use it.
    pub fn is_ready(&self) -> bool {
        self.access.is_some()
    }

    pub fn label(&self) -> String {
        format!("{} · {}", self.provider.label, self.model.label())
    }
}

/// Finds the provider and model to use. When neither is asked for, the available
/// keys and logins decide.
pub fn choose(
    catalog: &Catalog,
    wanted: Wanted<'_>,
    access: impl Fn(&Provider) -> Option<Access>,
) -> Result<Choice, String> {
    let find = |id: &str| catalog.provider(id).ok_or_else(|| format!("There is no provider called {id:?}."));
    let default = wanted.default_provider.unwrap_or(DEFAULT);
    let (provider, model) = match wanted {
        Wanted { provider: Some(id), model: Some(model), .. } => (find(id)?, Some(model)),
        Wanted { provider: Some(id), default_provider, default_model, .. } => {
            (find(id)?, default_model.filter(|_| default_provider == Some(id)))
        }
        Wanted { model: Some(model), .. } => with_model(catalog, model, default, &access)?,
        Wanted { default_provider: Some(id), default_model, .. } => (find(id)?, default_model),
        Wanted { default_model: Some(model), .. } => with_model(catalog, model, default, &access)?,
        _ => {
            let mut ready = ready(catalog, default, &access).into_iter();
            let first = ready.find(|provider| provider.default_model().is_some());
            (first.map_or_else(|| find(DEFAULT), Ok)?, None)
        }
    };
    let model = match model {
        Some(model) => provider.model(model),
        None => Arc::new(
            provider
                .default_model()
                .ok_or_else(|| format!("Choose a model of {} with --model.", provider.label))?
                .clone(),
        ),
    };
    Ok(Choice { access: access(provider), provider: provider.clone(), model })
}

/// Providers that can be used right now, the default first.
fn ready<'a>(catalog: &'a Catalog, default: &str, access: impl Fn(&Provider) -> Option<Access>) -> Vec<&'a Provider> {
    let chosen = |provider: &&Provider| provider.auth != Auth::None && access(provider).is_some();
    let mut ready: Vec<&Provider> = catalog.providers().iter().filter(chosen).collect();
    ready.sort_by_key(|provider| provider.id != default);
    ready
}

fn with_model<'a, 'm>(
    catalog: &'a Catalog,
    model: &'m str,
    default: &str,
    access: impl Fn(&Provider) -> Option<Access>,
) -> Result<(&'a Provider, Option<&'m str>), String> {
    let has_model = |provider: &&Provider| provider.models.iter().any(|known| known.id == model);
    if let Some(provider) = ready(catalog, default, access).into_iter().find(has_model) {
        return Ok((provider, Some(model)));
    }
    if let Some((id, rest)) = model.split_once('/')
        && let Some(provider) = catalog.provider(id)
    {
        return Ok((provider, Some(rest)));
    }
    let provider = catalog.providers().iter().find(has_model);
    let provider = provider.ok_or_else(|| format!("It is not clear which provider has {model:?}. Add --provider."))?;
    Ok((provider, Some(model)))
}

pub fn connect(choice: &Choice) -> Result<Arc<dyn LlmClient>, String> {
    let mut provider = choice.provider.clone();
    // For a proxy or a local stand-in.
    if let Ok(url) = std::env::var("KOSMO_BASE_URL") {
        provider.url = url;
    }
    let http = HttpClient::new().map_err(|error| error.to_string())?;
    let key = match &choice.access {
        Some(Access::Account(vault)) => {
            let login = ChatGpt(Codex::new(http.clone(), vault.clone()));
            return Ok(Arc::new(HttpLlm::with_login(http, provider, Arc::new(login))));
        }
        Some(Access::Key(key)) => Some(key.clone()),
        Some(Access::Open) => None,
        None => return Err(missing(&provider).to_string()),
    };
    Ok(Arc::new(HttpLlm::new(http, provider, key).map_err(|error| error.to_string())?))
}

struct ChatGpt(Codex);

#[async_trait]
impl Login for ChatGpt {
    async fn pass(&self, rejected: Option<&Pass>) -> Result<Pass, LlmError> {
        let account = self.0.fresh(rejected.map(|pass| pass.token.as_str())).await;
        let account = account.map_err(|error| match error {
            LoginError::Refused { message, .. } => {
                LlmError::LoginNeeded(format!("The ChatGPT login doesn't work any more: {message}. {SIGN_IN}"))
            }
            LoginError::Vault(error) => LlmError::LoginNeeded(format!("Can't read the ChatGPT login: {error}.")),
            // The next attempt can work.
            LoginError::Network(error) => LlmError::Network(error.to_string()),
            LoginError::Unexpected(message) => LlmError::Unavailable { message, retry_after: None },
        })?;
        Ok(Pass { token: account.access_token, account: account.account_id })
    }
}

const SIGN_IN: &str = "Sign in with /setup or `kosmo login codex`.";

/// Stands in for a provider until the user has entered a key for it, or signed in.
struct Closed(Provider);

#[async_trait]
impl LlmClient for Closed {
    async fn complete(&self, _: &LlmRequest<'_>, _: &mut (dyn FnMut(Delta) + Send)) -> Result<Completion, LlmError> {
        Err(missing(&self.0))
    }
}

fn missing(provider: &Provider) -> LlmError {
    if provider.auth == Auth::Codex {
        return LlmError::LoginNeeded(format!("{} needs a login. {SIGN_IN}", provider.label));
    }
    let key_env = provider.key_env.clone().unwrap_or_else(|| "the API key".to_owned());
    LlmError::MissingKey { provider: provider.label.clone(), key_env }
}

impl Choice {
    /// A connection that only says what is missing.
    pub fn without_access(&self) -> Arc<dyn LlmClient> {
        Arc::new(Closed(self.provider.clone()))
    }

    /// Why it can't be used, if so.
    pub fn problem(&self) -> Option<String> {
        (!self.is_ready()).then(|| missing(&self.provider).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose_with(wanted: Wanted<'_>, keys: &[&str]) -> Result<(String, String), String> {
        let access = |provider: &Provider| {
            let name = if provider.auth == Auth::Codex { Some("codex") } else { provider.key_env.as_deref() };
            name.filter(|name| keys.contains(name)).map(|_| Access::Key("key".to_owned()))
        };
        choose(&Catalog::bundled(), wanted, access).map(|choice| (choice.provider.id, choice.model.id.clone()))
    }

    fn chosen(provider: Option<&str>, model: Option<&str>, keys: &[&str]) -> Result<(String, String), String> {
        choose_with(Wanted { provider, model, ..Default::default() }, keys)
    }

    #[track_caller]
    fn assert_choice(choice: Result<(String, String), String>, provider: &str, model: &str) {
        assert_eq!(choice.unwrap(), (provider.to_owned(), model.to_owned()));
    }

    #[test]
    fn picks_the_provider_with_a_key() {
        assert_choice(chosen(None, None, &[]), "z", "glm-5.2");
        assert_choice(chosen(None, None, &["ANTHROPIC_API_KEY"]), "anthropic", "claude-opus-5-5");
        assert_choice(chosen(None, None, &["ANTHROPIC_API_KEY", "ZAI_API_KEY"]), "z", "glm-5.2");
        assert_choice(chosen(None, None, &["GEMINI_API_KEY"]), "gemini", "gemini-4-neon");
        assert_choice(chosen(None, None, &["codex"]), "codex", "gpt-6.2-sol");
        assert_choice(chosen(None, Some("gpt-6.2-sol"), &["codex"]), "codex", "gpt-6.2-sol");
    }

    #[test]
    fn settings_apply_unless_something_else_is_asked_for() {
        let settings =
            Wanted { default_provider: Some("openai"), default_model: Some("gpt-5.4"), ..Default::default() };
        assert_choice(choose_with(settings, &["ZAI_API_KEY"]), "openai", "gpt-5.4");
        assert_choice(choose_with(Wanted { model: Some("glm-5.2"), ..settings }, &["ZAI_API_KEY"]), "z", "glm-5.2");
        assert_choice(choose_with(Wanted { provider: Some("openai"), ..settings }, &[]), "openai", "gpt-5.4");
        assert_choice(choose_with(Wanted { provider: Some("z"), ..settings }, &[]), "z", "glm-5.2");
        let only_model = Wanted { default_model: Some("claude-opus-5-5"), ..Default::default() };
        assert_choice(choose_with(only_model, &["ZAI_API_KEY"]), "anthropic", "claude-opus-5-5");
    }

    #[test]
    fn model_names_can_carry_the_provider() {
        assert_choice(chosen(None, Some("claude-opus-5-5"), &["ZAI_API_KEY"]), "anthropic", "claude-opus-5-5");
        assert_choice(chosen(None, Some("anthropic/claude-new"), &[]), "anthropic", "claude-new");
        assert_choice(chosen(None, Some("openrouter/z-ai/glm-5.2"), &[]), "openrouter", "z-ai/glm-5.2");
        assert_choice(chosen(None, Some("openai/gpt-oss-120b"), &["GROQ_API_KEY"]), "groq", "openai/gpt-oss-120b");
        assert_choice(chosen(Some("ollama"), Some("qwen"), &[]), "ollama", "qwen");
        assert!(chosen(None, Some("unheard-of"), &[]).unwrap_err().contains("--provider"));
        assert!(chosen(Some("nope"), None, &[]).is_err());
        assert!(chosen(Some("openrouter"), None, &[]).unwrap_err().contains("--model"));
    }
}
