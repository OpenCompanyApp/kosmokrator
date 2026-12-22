use std::sync::Arc;

use async_trait::async_trait;
use kosmo_llm::{Api, Auth, Catalog, Completion, Delta, HttpLlm, LlmClient, LlmError, LlmRequest, Model, Provider};
use kosmo_net::HttpClient;

const DEFAULT: &str = "z";

#[derive(Debug, Clone)]
pub struct Choice {
    pub provider: Provider,
    pub model: Arc<Model>,
    key: Option<String>,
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
        self.provider.auth != Auth::Key || self.key.is_some()
    }

    pub fn label(&self) -> String {
        format!("{} · {}", self.provider.label, self.model.label())
    }
}

/// Finds the provider and model to use. When neither is asked for, the available
/// keys decide.
pub fn choose(
    catalog: &Catalog,
    wanted: Wanted<'_>,
    key: impl Fn(&Provider) -> Option<String>,
) -> Result<Choice, String> {
    let find = |id: &str| catalog.provider(id).ok_or_else(|| format!("There is no provider called {id:?}."));
    let default = wanted.default_provider.unwrap_or(DEFAULT);
    let (provider, model) = match wanted {
        Wanted { provider: Some(id), model: Some(model), .. } => (find(id)?, Some(model)),
        Wanted { provider: Some(id), default_provider, default_model, .. } => {
            (find(id)?, default_model.filter(|_| default_provider == Some(id)))
        }
        Wanted { model: Some(model), .. } => with_model(catalog, model, default, &key)?,
        Wanted { default_provider: Some(id), default_model, .. } => (find(id)?, default_model),
        Wanted { default_model: Some(model), .. } => with_model(catalog, model, default, &key)?,
        _ => {
            let mut ready = ready(catalog, default, &key).into_iter();
            let first = ready.find(|provider| supported(provider) && provider.default_model().is_some());
            (first.map_or_else(|| find(DEFAULT), Ok)?, None)
        }
    };
    if !supported(provider) {
        return Err(format!("{} is not supported yet in this version.", provider.label));
    }
    let model = match model {
        Some(model) => provider.model(model),
        None => Arc::new(
            provider
                .default_model()
                .ok_or_else(|| format!("Choose a model of {} with --model.", provider.label))?
                .clone(),
        ),
    };
    Ok(Choice { key: key(provider), provider: provider.clone(), model })
}

/// Providers that can be used right now, the default first.
fn ready<'a>(catalog: &'a Catalog, default: &str, key: impl Fn(&Provider) -> Option<String>) -> Vec<&'a Provider> {
    let mut ready: Vec<&Provider> =
        catalog.providers().iter().filter(|provider| provider.auth == Auth::Key && key(provider).is_some()).collect();
    ready.sort_by_key(|provider| provider.id != default);
    ready
}

fn with_model<'a, 'm>(
    catalog: &'a Catalog,
    model: &'m str,
    default: &str,
    key: impl Fn(&Provider) -> Option<String>,
) -> Result<(&'a Provider, Option<&'m str>), String> {
    let has_model = |provider: &&Provider| provider.models.iter().any(|known| known.id == model);
    if let Some(provider) = ready(catalog, default, key).into_iter().find(has_model) {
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

pub fn supported(provider: &Provider) -> bool {
    provider.api != Api::Codex
}

pub fn connect(choice: &Choice) -> Result<Arc<dyn LlmClient>, String> {
    let mut provider = choice.provider.clone();
    // For a proxy or a local stand-in.
    if let Ok(url) = std::env::var("KOSMO_BASE_URL") {
        provider.url = url;
    }
    let http = HttpClient::new().map_err(|error| error.to_string())?;
    Ok(Arc::new(HttpLlm::new(http, provider, choice.key.clone()).map_err(|error| error.to_string())?))
}

/// Stands in for a provider until the user has entered a key for it.
struct Keyless(Provider);

#[async_trait]
impl LlmClient for Keyless {
    async fn complete(&self, _: &LlmRequest<'_>, _: &mut (dyn FnMut(Delta) + Send)) -> Result<Completion, LlmError> {
        Err(missing_key(&self.0))
    }
}

fn missing_key(provider: &Provider) -> LlmError {
    let key_env = provider.key_env.clone().unwrap_or_else(|| "the API key".to_owned());
    LlmError::MissingKey { provider: provider.label.clone(), key_env }
}

impl Choice {
    /// A connection that only says what is missing.
    pub fn without_key(&self) -> Arc<dyn LlmClient> {
        Arc::new(Keyless(self.provider.clone()))
    }

    /// Why it can't be used, if so.
    pub fn problem(&self) -> Option<String> {
        (!self.is_ready()).then(|| missing_key(&self.provider).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose_with(wanted: Wanted<'_>, keys: &[&str]) -> Result<(String, String), String> {
        let key = |provider: &Provider| {
            provider.key_env.as_deref().filter(|name| keys.contains(name)).map(|_| "key".to_owned())
        };
        choose(&Catalog::bundled(), wanted, key).map(|choice| (choice.provider.id, choice.model.id.clone()))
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
        assert!(chosen(Some("codex"), None, &[]).unwrap_err().contains("not supported yet"));
    }
}
