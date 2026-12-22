//! Replaces a conversation that gets too long with a summary of it.

use std::fmt::Write;

use kosmo_llm::{Message, ToolCall};
use serde::Deserialize;

use crate::Fact;

/// How full the context may get before it is summarized, in percent.
pub const COMPACT_AT: u8 = 75;

/// The user's own words that are kept next to the summary, in bytes.
const MAX_WORDS: usize = 40_000;

const SUMMARIZER: &str = include_str!("../data/compact.md");

/// Asks for the summary at the end of the conversation itself, which providers
/// have in their cache.
pub(crate) fn request() -> Message {
    Message::notice(format!(
        "This conversation is about to exceed the context window. Don't continue the work and don't call tools now. \
         {SUMMARIZER}"
    ))
}

/// The system prompt and message for summarizing a transcript, used when the
/// conversation itself doesn't fit any more.
pub(crate) fn transcript_request(messages: &[Message], window: u64) -> (String, Vec<Message>) {
    // About half of the window, at four bytes per token.
    let transcript = transcript(messages, (window * 2) as usize);
    let system = format!("You summarize the conversation between a user and a coding agent. {SUMMARIZER}");
    (system, vec![Message::user(format!("<conversation>\n{transcript}</conversation>"))])
}

/// The newest messages that fit, each of them shortened.
fn transcript(messages: &[Message], limit: usize) -> String {
    let mut parts = Vec::new();
    let mut length = 0;
    for message in messages.iter().rev() {
        let part = describe(message);
        length += part.len();
        if length > limit {
            parts.push("[Earlier messages are left out.]\n".to_owned());
            break;
        }
        parts.push(part);
    }
    parts.reverse();
    parts.concat()
}

fn describe(message: &Message) -> String {
    let mut text = String::new();
    let _ = match message {
        Message::User { text: words } => writeln!(text, "[user] {}", shorten(words, 8000)),
        Message::Notice { text: words } => writeln!(text, "[notice] {}", shorten(words, 8000)),
        Message::Assistant(message) => {
            if !message.text.is_empty() {
                let _ = writeln!(text, "[agent] {}", shorten(&message.text, 4000));
            }
            for ToolCall { name, arguments, .. } in &message.tool_calls {
                let _ = writeln!(text, "[agent calls {name}] {}", shorten(&arguments.to_string(), 1500));
            }
            Ok(())
        }
        Message::ToolResults { results } => {
            for result in results {
                let _ = writeln!(text, "[{} returned] {}", result.name, shorten(&result.output, 1500));
            }
            Ok(())
        }
    };
    text
}

/// Keeps the start and the end.
fn shorten(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let start = text.floor_char_boundary(limit * 2 / 3);
    let end = text.ceil_char_boundary(text.len() - limit / 3);
    format!("{} [… {} bytes left out …] {}", &text[..start], end - start, &text[end..])
}

#[derive(Debug, PartialEq)]
pub(crate) struct Summary {
    pub text: String,
    pub facts: Vec<Fact>,
}

/// Reads the model's answer. `None` when it contains no summary.
pub(crate) fn parse(answer: &str) -> Option<Summary> {
    let facts = between(answer, "<facts>", "</facts>")
        .and_then(|json| {
            #[derive(Deserialize)]
            struct Lenient(#[serde(deserialize_with = "fact_or_nothing")] Option<Fact>);
            fn fact_or_nothing<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Fact>, D::Error> {
                Ok(serde_json::from_value(serde_json::Value::deserialize(input)?).ok())
            }
            serde_json::from_str::<Vec<Lenient>>(strip_fence(json)).ok()
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|lenient| lenient.0)
        .filter(|fact| !fact.title.trim().is_empty() && !fact.content.trim().is_empty())
        .collect();
    let text = match between(answer, "<summary>", "</summary>") {
        Some(text) => text,
        // Without the markers, everything before the facts is the summary.
        None => answer.split("<facts>").next().unwrap_or_default(),
    };
    let text = text.trim();
    (text.len() >= 20).then(|| Summary { text: text.to_owned(), facts })
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = text.find(start)? + start.len();
    let rest = &text[from..];
    Some(rest.find(end).map_or(rest, |to| &rest[..to]))
}

fn strip_fence(text: &str) -> &str {
    let text = text.trim();
    let text = text.strip_prefix("```json").or_else(|| text.strip_prefix("```")).unwrap_or(text);
    text.strip_suffix("```").unwrap_or(text).trim()
}

/// The message the conversation goes on with.
pub(crate) fn continuation(summary: &str, messages: &[Message]) -> Message {
    let mut text = format!(
        "The earlier part of this conversation didn't fit any more. This is a summary of it; the work goes on where \
         it stopped.\n\n{summary}"
    );
    let words = users_words(messages);
    if !words.is_empty() {
        let _ = write!(text, "\n\n# What the user wrote, word for word\n");
        for word in words {
            let _ = write!(text, "\n<user-message>\n{word}\n</user-message>\n");
        }
    }
    text.push_str("\nRead files again before you change them.");
    Message::Notice { text }
}

/// The user's messages, oldest first. When there are too many, the oldest are
/// left out, except the very first: it usually says what this is about.
fn users_words(messages: &[Message]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for message in messages {
        match message {
            Message::User { text } => all.push(shorten(text, MAX_WORDS / 4)),
            // A conversation that was summarized before keeps them in its summary.
            Message::Notice { text } if text.contains("<user-message>") => {
                all.extend(
                    text.split("<user-message>\n")
                        .skip(1)
                        .filter_map(|part| part.split("\n</user-message>").next())
                        .map(str::to_owned),
                );
            }
            _ => {}
        }
    }
    let mut room = MAX_WORDS.saturating_sub(all.first().map_or(0, String::len));
    let kept = all
        .iter()
        .skip(1)
        .rev()
        .take_while(|text| {
            let fits = text.len() <= room;
            room = room.saturating_sub(text.len());
            fits
        })
        .count();
    let start = all.len() - kept;
    if start > 1 {
        all.splice(1..start, ["[Some messages are left out here.]".to_owned()]);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FactKind;

    #[test]
    fn reads_summaries_and_facts() {
        let answer = "Sure.\n<summary>\n## Goal\nShip the parser.\n</summary>\n<facts>\n```json\n[\
            {\"kind\":\"decision\",\"title\":\"Parser\",\"content\":\"By hand\"},\
            {\"kind\":\"nonsense\",\"title\":\"x\",\"content\":\"y\"},\
            {\"kind\":\"user\",\"title\":\" \",\"content\":\"y\"}]\n```\n</facts>";
        let summary = parse(answer).unwrap();
        assert_eq!(summary.text, "## Goal\nShip the parser.");
        assert_eq!(
            summary.facts,
            [Fact { kind: FactKind::Decision, title: "Parser".into(), content: "By hand".into() }]
        );

        assert_eq!(parse("Just a summary without any markers.").unwrap().facts, []);
        assert_eq!(parse("<summary>Cut off in the middle of the").unwrap().text, "Cut off in the middle of the");
        assert_eq!(parse("<summary></summary>"), None);
        assert_eq!(parse("no"), None);
    }

    #[test]
    fn keeps_what_the_user_wrote_also_across_several_summaries() {
        let first = continuation("One.", &[Message::user("build it"), Message::notice("x"), Message::user("in Rust")]);
        let second = continuation("Two.", &[first, Message::user("with tests")]);
        let Message::Notice { text } = second else { panic!() };
        let position = |word: &str| text.find(word).unwrap_or_else(|| panic!("{word} is missing: {text}"));
        assert!(position("Two.") < position("build it"));
        assert!(position("build it") < position("in Rust") && position("in Rust") < position("with tests"));
        assert!(!text.contains("One."));

        let many: Vec<Message> = (0..50).map(|n| Message::user(format!("{n:02} {}", "x".repeat(5000)))).collect();
        let words = users_words(&many);
        assert!(words.iter().map(String::len).sum::<usize>() < MAX_WORDS + 100);
        assert!(words[0].starts_with("00") && words[1].starts_with('[') && words.last().unwrap().starts_with("49"));
    }

    #[test]
    fn transcripts_stay_within_their_limit() {
        let messages: Vec<Message> = (0..100).map(|n| Message::user(format!("{n} {}", "é".repeat(20_000)))).collect();
        let text = transcript(&messages, 50_000);
        assert!(text.len() <= 50_100 && text.starts_with("[Earlier") && text.contains("[user] 99 "));
    }
}
