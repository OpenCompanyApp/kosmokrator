use std::{
    hash::{BuildHasher, Hasher, RandomState},
    time::Duration,
};

use crate::{Completion, Delta, LlmClient, LlmError, LlmRequest};

/// Sends a request again after rate limits, outages and network problems.
///
/// Nothing of a response is kept until it is complete, so a stream that breaks
/// halfway can be retried too; `Delta::Retry` tells the screen to start over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Attempts in total; `None` keeps trying until the user interrupts.
    pub max_attempts: Option<u32>,
}

impl RetryPolicy {
    const LONGEST: Duration = Duration::from_secs(60);

    pub async fn complete(
        &self,
        client: &dyn LlmClient,
        request: &LlmRequest<'_>,
        on_delta: &mut (dyn FnMut(Delta) + Send),
    ) -> Result<Completion, LlmError> {
        let mut attempt = 1;
        loop {
            let error = match client.complete(request, on_delta).await {
                Ok(completion) => return Ok(completion),
                Err(error) => error,
            };
            if !error.is_transient() || self.max_attempts.is_some_and(|max| attempt >= max) {
                return Err(error);
            }
            let delay = error.retry_after().unwrap_or_else(|| Self::backoff(attempt)).min(Self::LONGEST);
            on_delta(Delta::Retry { attempt, delay, reason: error.to_string() });
            tokio::time::sleep(delay).await;
            attempt += 1;
        }
    }

    /// 2, 4, 8, … seconds with up to 15% spread, so a swarm doesn't retry in step.
    fn backoff(attempt: u32) -> Duration {
        let base = f64::from(1u32 << attempt.min(6)).min(Self::LONGEST.as_secs_f64());
        let random = RandomState::new().build_hasher().finish() as f64 / u64::MAX as f64;
        Duration::from_secs_f64(base * (0.85 + 0.3 * random))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Effort,
        testing::{ScriptedLlm, model, say},
    };

    fn overloaded() -> LlmError {
        LlmError::Unavailable { message: "busy".into(), retry_after: None }
    }

    async fn run(policy: RetryPolicy, client: &ScriptedLlm) -> (Result<Completion, LlmError>, Vec<Delta>) {
        let model = model();
        let request = LlmRequest {
            model: &model,
            system: "",
            messages: &[],
            tools: &[],
            effort: Effort::High,
            max_tokens: None,
            temperature: None,
        };
        let mut deltas = Vec::new();
        let result = policy.complete(client, &request, &mut |delta| deltas.push(delta)).await;
        (result, deltas)
    }

    #[tokio::test(start_paused = true)]
    async fn retries_transient_errors_only() {
        let client = ScriptedLlm::new([Err(overloaded()), Err(LlmError::Network("gone".into())), say("ok")]);
        let (result, deltas) = run(RetryPolicy { max_attempts: None }, &client).await;
        assert_eq!(result.unwrap().message.text, "ok");
        assert_eq!(deltas.iter().filter(|delta| matches!(delta, Delta::Retry { .. })).count(), 2);

        let client = ScriptedLlm::new([Err(LlmError::Unauthorized("no".into())), say("never")]);
        assert!(run(RetryPolicy { max_attempts: None }, &client).await.0.is_err());
        assert_eq!(client.remaining(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn stops_at_the_limit_and_honours_retry_after() {
        let limited =
            || Err(LlmError::RateLimited { message: "slow".into(), retry_after: Some(Duration::from_secs(7)) });
        let client = ScriptedLlm::new([limited(), limited(), say("never")]);
        let started = tokio::time::Instant::now();
        let (result, _) = run(RetryPolicy { max_attempts: Some(2) }, &client).await;
        assert!(matches!(result, Err(LlmError::RateLimited { .. })));
        assert_eq!(started.elapsed(), Duration::from_secs(7));
    }
}
