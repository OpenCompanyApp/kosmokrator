//! A model that follows a script, for tests of everything built on top.

use std::{
    collections::VecDeque,
    sync::{Mutex, PoisonError},
};

use async_trait::async_trait;
use serde_json::Value;

use crate::{
    AssistantMessage, Completion, Delta, LlmClient, LlmError, LlmRequest, Message, Model, Price, StopReason, ToolCall,
    Usage,
};

pub type Step = Result<Completion, LlmError>;

/// Answers each request with the next step and records what it was asked.
#[derive(Default)]
pub struct ScriptedLlm {
    steps: Mutex<VecDeque<Step>>,
    requests: Mutex<Vec<Recorded>>,
}

#[derive(Debug, Clone)]
pub struct Recorded {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<String>,
}

impl ScriptedLlm {
    pub fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self { steps: Mutex::new(steps.into_iter().collect()), requests: Mutex::default() }
    }

    pub fn push(&self, step: Step) {
        self.steps.lock().unwrap_or_else(PoisonError::into_inner).push_back(step);
    }

    pub fn remaining(&self) -> usize {
        self.steps.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

#[async_trait]
impl LlmClient for ScriptedLlm {
    async fn complete(&self, request: &LlmRequest<'_>, on_delta: &mut (dyn FnMut(Delta) + Send)) -> Step {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).push(Recorded {
            system: request.system.to_owned(),
            messages: request.messages.to_vec(),
            tools: request.tools.iter().map(|tool| tool.name.clone()).collect(),
        });
        let step = self.steps.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
        // An unfinished script is a model that never answers.
        let Some(step) = step else { return std::future::pending().await };
        if let Ok(completion) = &step {
            for word in completion.message.text.split_inclusive(' ') {
                on_delta(Delta::Text(word.to_owned()));
                tokio::task::yield_now().await;
            }
        }
        step
    }
}

pub fn model() -> Model {
    Model {
        id: "test-model".into(),
        name: None,
        context: 100_000,
        max_output: None,
        price: Some(Price { input: 1.0, output: 10.0, cache_read: None, cache_write: None }),
        reasoning: false,
        reasoning_style: None,
        efforts: None,
        refusal_fallback: false,
    }
}

fn completion(message: AssistantMessage) -> Step {
    let usage = Usage { input: 1000, output: 100, ..Default::default() };
    Ok(Completion { message, usage, stop: StopReason::Finished })
}

/// A plain answer.
pub fn say(text: &str) -> Step {
    completion(AssistantMessage { text: text.into(), ..Default::default() })
}

/// An answer that calls tools, with ids `call_0`, `call_1`, …
pub fn call(calls: impl IntoIterator<Item = (&'static str, Value)>) -> Step {
    let tool_calls = calls
        .into_iter()
        .enumerate()
        .map(|(index, (name, arguments))| ToolCall { id: format!("call_{index}"), name: name.into(), arguments })
        .collect();
    completion(AssistantMessage { tool_calls, ..Default::default() })
}
