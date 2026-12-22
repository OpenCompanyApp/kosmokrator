use std::sync::Arc;

use kosmo_llm::{Api, Auth, Catalog, HttpLlm, LlmClient, Model, Provider};
use kosmo_net::HttpClient;

const DEFAULT: &str = "z";

#[derive(Debug)]
pub struct Choice {
    pub provider: Provider,
    pub model: Arc<Model>,
    key: Option<String>,
}

/// Finds the provider and model to use. Without a provider, the model name or
/// the available keys decide.
pub fn choose(
    provider: Option<&str>,
    model: Option<&str>,
    variable: impl Fn(&str) -> Option<String>,
) -> Result<Choice, String> {
    let catalog = Catalog::bundled();
    let key =
        |provider: &Provider| provider.key_env.as_deref().and_then(&variable).filter(|key| !key.trim().is_empty());
    // Providers that can be used right now, the default first.
    let mut ready: Vec<&Provider> =
        catalog.providers().iter().filter(|provider| provider.auth == Auth::Key && key(provider).is_some()).collect();
    ready.sort_by_key(|provider| provider.id != DEFAULT);

    let (provider, model) = match (provider, model) {
        (Some(id), model) => {
            (catalog.provider(id).ok_or_else(|| format!("There is no provider called {id:?}."))?, model)
        }
        (None, Some(model)) => {
            let has_model = |provider: &&&Provider| provider.models.iter().any(|known| known.id == model);
            let prefixed = model.split_once('/').and_then(|(id, rest)| Some((catalog.provider(id)?, rest)));
            if let Some(provider) = ready.iter().find(has_model) {
                (*provider, Some(model))
            } else if let Some((provider, rest)) = prefixed {
                (provider, Some(rest))
            } else if let Some(provider) = catalog.providers().iter().find(|provider| has_model(&provider)) {
                (provider, Some(model))
            } else {
                return Err(format!("It is not clear which provider has {model:?}. Add --provider."));
            }
        }
        (None, None) => {
            let first = ready.iter().find(|provider| supported(provider) && provider.default_model().is_some());
            let fallback = catalog.provider(DEFAULT).ok_or("The default provider is missing.")?;
            (first.copied().unwrap_or(fallback), None)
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

fn supported(provider: &Provider) -> bool {
    matches!(provider.api, Api::Openai | Api::Anthropic)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(provider: Option<&str>, model: Option<&str>, keys: &[&str]) -> Result<(String, String), String> {
        choose(provider, model, |name| keys.contains(&name).then(|| "key".to_owned()))
            .map(|choice| (choice.provider.id, choice.model.id.clone()))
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
        assert_choice(chosen(None, None, &["GEMINI_API_KEY"]), "z", "glm-5.2");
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
