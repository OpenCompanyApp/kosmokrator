//! Text for a plain terminal.

use kosmo_agent::{Action, AgentId, Reach};
use kosmo_llm::Usage;

/// Makes characters visible that would otherwise control the terminal or hide
/// what a text really says.
pub fn visible(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            '\0'..='\u{1f}' => char::from_u32(c as u32 + 0x2400).unwrap_or('\u{fffd}'),
            '\u{7f}'..='\u{9f}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
                '\u{fffd}'
            }
            c => c,
        })
        .collect()
}

/// The first line, shortened to `width` characters.
pub fn one_line(text: &str, width: usize) -> String {
    let mut lines = text.trim().lines();
    let first = lines.next().unwrap_or_default();
    let short: String = first.chars().take(width).collect();
    let cut = short.len() < first.len() || lines.next().is_some();
    format!("{}{}", visible(&short), if cut { "…" } else { "" })
}

pub fn action(action: &Action) -> String {
    let (what, detail) = match action {
        Action::Read { path } => ("Read", path.display().to_string()),
        Action::Write { path } => ("Write", path.display().to_string()),
        Action::Command { command, reach, reason } => {
            let what = match reach {
                Reach::Project => "Run",
                Reach::Network => "Run with network",
                Reach::Full => "Run outside the sandbox",
            };
            let reason = reason.as_ref().map(|reason| format!("\n  Reason: {reason}")).unwrap_or_default();
            (what, format!("{command}{reason}"))
        }
        Action::Network { url } => ("Open", url.clone()),
        Action::External { server, tool } => ("Use", format!("{tool} of {server}")),
    };
    format!("{what} {}", visible(&detail))
}

/// What each agent has used so far.
#[derive(Default)]
pub struct Spent(Vec<(AgentId, Usage, Option<f64>)>);

impl Spent {
    pub fn set(&mut self, agent: &AgentId, usage: Usage, cost: Option<f64>) {
        match self.0.iter_mut().find(|(known, ..)| known == agent) {
            Some(known) => (known.1, known.2) = (usage, cost),
            None => self.0.push((agent.clone(), usage, cost)),
        }
    }

    pub fn total(&self) -> (Usage, Option<f64>) {
        self.0.iter().fold((Usage::default(), None), |(mut usage, cost), (_, more, extra)| {
            usage += *more;
            (
                usage,
                if cost.is_none() && extra.is_none() { None } else { Some(cost.unwrap_or(0.0) + extra.unwrap_or(0.0)) },
            )
        })
    }
}

pub fn usage(total: &Usage, cost: Option<f64>) -> String {
    let cost = cost.map(|cost| format!(" · ${cost:.2}")).unwrap_or_default();
    format!("{} in · {} out{cost}", count(total.input), count(total.output))
}

fn count(tokens: u64) -> String {
    match tokens {
        0..1000 => tokens.to_string(),
        1000..1_000_000 => format!("{:.1}k", tokens as f64 / 1000.0),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_characters_become_visible() {
        assert_eq!(visible("a\x1b[2Jb\r\n\u{202e}c"), "a␛[2Jb␍\n\u{fffd}c");
        assert_eq!(one_line("  ls -la\nrm x", 80), "ls -la…");
        assert_eq!(one_line("héllo", 2), "hé…");
        assert_eq!(one_line("ls", 2), "ls");
    }
}
