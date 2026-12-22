//! Results of tools as text, which is what models get to see here.

use serde_json::Value;

/// What a tool returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub text: String,
    /// The tool ran and reports a problem.
    pub is_error: bool,
}

pub fn read(result: &Value) -> Outcome {
    let blocks = result["content"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut parts: Vec<String> = blocks.iter().map(block).filter(|part| !part.is_empty()).collect();
    // Tools should repeat structured results as text, but not all do.
    if parts.is_empty()
        && let Some(value) = result.get("structuredContent").filter(|value| !value.is_null())
    {
        parts.push(serde_json::to_string_pretty(value).unwrap_or_default());
    }
    Outcome {
        text: if parts.is_empty() { "(No output.)".to_owned() } else { parts.join("\n\n") },
        is_error: result["isError"] == true,
    }
}

fn block(block: &Value) -> String {
    let text = |name: &str| block[name].as_str().unwrap_or_default();
    match text("type") {
        "text" => text("text").trim_end().to_owned(),
        kind @ ("image" | "audio") => {
            let size = text("data").len() / 4 * 3;
            format!("[{kind}, {}, {} KB; it can't be shown here]", text("mimeType"), size.div_ceil(1000))
        }
        "resource_link" => {
            let title = [text("title"), text("name")].into_iter().find(|title| !title.is_empty()).unwrap_or("Link");
            match text("description") {
                "" => format!("[{title}]({})", text("uri")),
                description => format!("[{title}]({}): {description}", text("uri")),
            }
        }
        "resource" => {
            let resource = &block["resource"];
            let uri = resource["uri"].as_str().unwrap_or_default();
            match resource["text"].as_str() {
                Some(text) => format!("{uri}:\n{}", text.trim_end()),
                None => {
                    let size = resource["blob"].as_str().map_or(0, str::len) / 4 * 3;
                    format!("[{uri}, {} KB of data; it can't be shown here]", size.div_ceil(1000))
                }
            }
        }
        _ => block.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn everything_becomes_text() {
        let result = json!({"isError": true, "content": [
            {"type": "text", "text": "Hello\n"},
            {"type": "image", "mimeType": "image/png", "data": "A".repeat(4000)},
            {"type": "resource_link", "uri": "file:///a", "name": "a", "description": "A file"},
            {"type": "resource", "resource": {"uri": "file:///b", "text": "B"}},
        ]});
        let Outcome { text, is_error } = read(&result);
        assert!(is_error);
        assert_eq!(
            text,
            "Hello\n\n[image, image/png, 3 KB; it can't be shown here]\n\n[a](file:///a): A file\n\nfile:///b:\nB"
        );
        assert_eq!(read(&json!({"structuredContent": {"a": 1}})).text, "{\n  \"a\": 1\n}");
        assert_eq!(read(&json!({"content": []})).text, "(No output.)");
    }
}
