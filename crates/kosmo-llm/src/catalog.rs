use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::Effort;

/// Known providers and models. Users can add their own or override fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    providers: Vec<Provider>,
}

/// The wire format a provider speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Api {
    /// Chat Completions.
    Openai,
    /// OpenAI's own newer interface.
    Responses,
    Anthropic,
    Gemini,
    Codex,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    #[default]
    Key,
    Codex,
    None,
}

/// How a provider wants to be told how hard to think.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningStyle {
    /// No request parameter.
    #[default]
    None,
    /// `reasoning_effort`, as OpenAI does.
    Effort,
    /// Claude's adaptive thinking plus `output_config.effort`.
    Adaptive,
    /// Claude models before 4.6: a fixed number of thinking tokens.
    Budget,
    /// Z.AI's `thinking` object.
    Glm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub label: String,
    pub api: Api,
    pub url: String,
    #[serde(default)]
    pub auth: Auth,
    /// Environment variable that holds the API key.
    #[serde(default)]
    pub key_env: Option<String>,
    #[serde(default)]
    pub reasoning: ReasoningStyle,
    #[serde(default = "yes")]
    pub temperature: bool,
    /// Whether `stream_options.include_usage` is understood. Ollama hangs on it.
    #[serde(default = "yes")]
    pub stream_usage: bool,
    /// Whether explicit `cache_control` markers are understood.
    #[serde(default)]
    pub cache_control: bool,
    /// Whether earlier reasoning has to be sent back with tool results.
    #[serde(default)]
    pub echo_reasoning: bool,
    #[serde(default = "max_tokens")]
    pub max_tokens_field: String,
    #[serde(default)]
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub context: u64,
    #[serde(default)]
    pub max_output: Option<u32>,
    #[serde(default)]
    pub price: Option<Price>,
    #[serde(default)]
    pub reasoning: bool,
    /// Overrides the provider's style for this model.
    #[serde(default)]
    pub reasoning_style: Option<ReasoningStyle>,
    /// Effort levels the model accepts, when it does not accept all of them.
    #[serde(default)]
    pub efforts: Option<Vec<Effort>>,
    /// Lets Anthropic answer with another Claude model when this one declines.
    #[serde(default)]
    pub refusal_fallback: bool,
}

/// US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cache_read: Option<f64>,
    #[serde(default)]
    pub cache_write: Option<f64>,
}

fn yes() -> bool {
    true
}

fn max_tokens() -> String {
    "max_tokens".to_owned()
}

impl Catalog {
    pub fn bundled() -> Self {
        serde_json::from_str(include_str!("../data/catalog.json")).expect("the bundled catalogue is valid")
    }

    pub fn providers(&self) -> &[Provider] {
        &self.providers
    }

    pub fn provider(&self, id: &str) -> Option<&Provider> {
        let id = match id {
            "zhipuai" | "glm" | "glm-coding" => "z-api",
            "kimi-for-coding" => "kimi-coding",
            other => other,
        };
        self.providers.iter().find(|provider| provider.id == id)
    }

    /// Adds a provider, or replaces the one with the same id.
    pub fn insert(&mut self, provider: Provider) {
        match self.providers.iter_mut().find(|known| known.id == provider.id) {
            Some(known) => *known = provider,
            None => self.providers.push(provider),
        }
    }
}

impl Provider {
    /// Finds a model; unknown ids get careful defaults, so new models work
    /// before the catalogue knows them.
    pub fn model(&self, id: &str) -> Arc<Model> {
        Arc::new(self.models.iter().find(|model| model.id == id).cloned().unwrap_or_else(|| Model {
            id: id.to_owned(),
            name: None,
            context: 128_000,
            max_output: None,
            price: None,
            reasoning: true,
            reasoning_style: None,
            efforts: None,
            refusal_fallback: false,
        }))
    }

    pub fn default_model(&self) -> Option<&Model> {
        self.models.first()
    }
}

impl Model {
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    /// The nearest level this model accepts, preferring the lower one.
    pub(crate) fn supported_effort(&self, wanted: Effort) -> Effort {
        let Some(levels) = self.efforts.as_deref().filter(|levels| !levels.is_empty()) else {
            return wanted;
        };
        let lower = levels.iter().filter(|level| **level <= wanted).max();
        *lower.or_else(|| levels.iter().min()).unwrap_or(&wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_catalogue_is_complete() {
        let catalog = Catalog::bundled();
        assert!(catalog.providers().len() >= 20);
        for provider in catalog.providers() {
            assert!(provider.url.starts_with("http"), "{}", provider.id);
            assert_eq!(provider.auth == Auth::Key, provider.key_env.is_some(), "{}", provider.id);
        }
        assert_eq!(catalog.provider("glm").unwrap().id, "z-api");
        assert_eq!(catalog.provider("z").unwrap().default_model().unwrap().id, "glm-5.2");
        assert_eq!(catalog.provider("ollama").unwrap().model("new").context, 128_000);
    }

    #[test]
    fn effort_falls_back_to_a_supported_level() {
        let catalog = Catalog::bundled();
        let model = catalog.provider("anthropic").unwrap().model("claude-sonnet-4-6");
        assert_eq!(model.supported_effort(Effort::Xhigh), Effort::High);
        assert_eq!(model.supported_effort(Effort::Off), Effort::Low);
    }
}
