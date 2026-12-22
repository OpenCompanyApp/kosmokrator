use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
};

use kosmo_llm::{ToolCall, ToolResult};

/// Calls that are looked at.
const WINDOW: usize = 12;
/// How often the same call may have the same result.
const REPEATS: usize = 3;
/// How many answers a warning gets to have an effect.
const PATIENCE: u32 = 2;

/// Notices when an agent keeps doing the same thing with the same result.
#[derive(Debug, Default)]
pub(crate) struct Repetition {
    recent: VecDeque<u64>,
    warnings: u32,
    since_warning: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Advice {
    GoOn,
    Warn,
    Stop,
}

impl Repetition {
    /// Looks at the calls of one answer and their results.
    pub fn check(&mut self, calls: &[ToolCall], results: &[ToolResult]) -> Advice {
        let mut stuck = false;
        for (call, result) in calls.iter().zip(results) {
            let mut hasher = DefaultHasher::new();
            (&call.name, call.arguments.to_string(), &result.output).hash(&mut hasher);
            let hash = hasher.finish();
            self.recent.push_back(hash);
            if self.recent.len() > WINDOW {
                self.recent.pop_front();
            }
            stuck |= self.recent.iter().filter(|known| **known == hash).count() >= REPEATS;
        }
        self.since_warning += 1;
        if !stuck {
            if self.since_warning > PATIENCE {
                self.warnings = 0;
            }
            return Advice::GoOn;
        }
        if self.warnings > 0 && self.since_warning < PATIENCE {
            return Advice::GoOn;
        }
        self.since_warning = 0;
        self.warnings += 1;
        if self.warnings > 2 { Advice::Stop } else { Advice::Warn }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn step(repetition: &mut Repetition, argument: u32, output: u32) -> Advice {
        let call = ToolCall { id: String::new(), name: "a".into(), arguments: json!({"n": argument}) };
        let result =
            ToolResult { call_id: String::new(), name: "a".into(), output: output.to_string(), is_error: false };
        repetition.check(&[call], &[result])
    }

    #[test]
    fn repeating_leads_to_warnings_and_then_to_the_end() {
        let mut repetition = Repetition::default();
        let advice: Vec<Advice> = (0..8).map(|_| step(&mut repetition, 1, 1)).collect();
        use Advice::*;
        assert_eq!(advice, [GoOn, GoOn, Warn, GoOn, Warn, GoOn, Stop, GoOn]);
    }

    #[test]
    fn progress_is_not_repetition() {
        let mut repetition = Repetition::default();
        assert!((0..20).all(|n| step(&mut repetition, 1, n) == Advice::GoOn), "the result changes");
        assert!((0..20).all(|n| step(&mut repetition, n, 1) == Advice::GoOn), "the call changes");
        for _ in 0..3 {
            step(&mut repetition, 1, 1);
        }
        assert!((100..112).all(|n| step(&mut repetition, n, n) == Advice::GoOn));
        assert_eq!(repetition.warnings, 0, "a warning that helped is forgotten");
    }
}
