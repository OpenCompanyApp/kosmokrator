//! What the protocol without sessions repeats in HTTP headers.

use std::collections::HashSet;

use base64::{Engine, prelude::BASE64_STANDARD};
use serde_json::Value;

/// Arguments of a tool that also travel as a header: the header's name and
/// where the argument is.
pub(crate) type Mirrored = Vec<(String, Vec<String>)>;

/// Finds the annotated arguments in a schema. Fails when one is not allowed,
/// which makes the whole tool unusable over HTTP.
pub(crate) fn mirrored(schema: &Value) -> Result<Mirrored, String> {
    let mut found = Vec::new();
    collect(schema, Some(&mut Vec::new()), &mut found)?;
    let mut names = HashSet::new();
    match found.iter().find(|(name, _)| !names.insert(name.to_lowercase())) {
        Some((name, _)) => Err(format!("it uses the header {name:?} twice")),
        None => Ok(found),
    }
}

/// `path` is `None` where annotations are not allowed.
fn collect(schema: &Value, mut path: Option<&mut Vec<String>>, found: &mut Mirrored) -> Result<(), String> {
    match schema {
        Value::Object(fields) => {
            if let Some(name) = fields.get("x-mcp-header") {
                let name = name.as_str().filter(|name| is_token(name)).ok_or("it names an invalid header")?;
                let plain =
                    matches!(fields.get("type").and_then(Value::as_str), Some("string" | "integer" | "boolean"));
                match &path {
                    Some(path) if plain && !path.is_empty() => found.push((name.to_owned(), path.to_vec())),
                    _ => return Err(format!("the header {name:?} belongs to an argument that can't have one")),
                }
            }
            for (key, value) in fields {
                match (key.as_str(), value, &mut path) {
                    ("properties", Value::Object(properties), Some(path)) => {
                        for (name, schema) in properties {
                            path.push(name.clone());
                            collect(schema, Some(path), found)?;
                            path.pop();
                        }
                    }
                    // Data, not schemas.
                    ("default" | "const" | "enum" | "examples", ..) => {}
                    _ => collect(value, None, found)?,
                }
            }
            Ok(())
        }
        Value::Array(items) => items.iter().try_for_each(|item| collect(item, None, found)),
        _ => Ok(()),
    }
}

fn is_token(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

/// The headers for one call.
pub(crate) fn for_call(mirrored: &Mirrored, arguments: &Value) -> Vec<(String, String)> {
    let value = |path: &[String]| match path.iter().fold(arguments, |value, name| &value[name]) {
        Value::String(text) => Some(text.clone()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    let headers = mirrored.iter().filter_map(|(name, path)| Some((format!("Mcp-Param-{name}"), encode(&value(path)?))));
    headers.collect()
}

pub(crate) fn encode(value: &str) -> String {
    let safe = value.bytes().all(|byte| matches!(byte, b' '..=b'~' | b'\t'))
        && value.trim() == value
        && !(value.starts_with("=?base64?") && value.ends_with("?="));
    if safe { value.to_owned() } else { format!("=?base64?{}?=", BASE64_STANDARD.encode(value)) }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn values_are_encoded_as_specified() {
        assert_eq!(encode("us-west1"), "us-west1");
        assert_eq!(encode("Hello, 世界"), "=?base64?SGVsbG8sIOS4lueVjA==?=");
        assert_eq!(encode(" padded "), "=?base64?IHBhZGRlZCA=?=");
        assert_eq!(encode("line1\nline2"), "=?base64?bGluZTEKbGluZTI=?=");
        assert_eq!(encode("=?base64?literal?="), "=?base64?PT9iYXNlNjQ/bGl0ZXJhbD89?=");
    }

    #[test]
    fn arguments_become_headers() {
        let schema = json!({"type": "object", "properties": {
            "region": {"type": "string", "x-mcp-header": "Region"},
            "options": {"type": "object", "properties": {"dry": {"type": "boolean", "x-mcp-header": "Dry"}}},
            "query": {"type": "string"},
        }});
        let mirrored = mirrored(&schema).unwrap();
        let headers = for_call(&mirrored, &json!({"region": "eu", "options": {"dry": true}, "query": "x"}));
        assert_eq!(headers, [("Mcp-Param-Region".into(), "eu".into()), ("Mcp-Param-Dry".into(), "true".into())]);
        assert!(for_call(&mirrored, &json!({"region": null})).is_empty());
    }

    #[test]
    fn wrong_annotations_are_refused() {
        let with = |schema: Value| mirrored(&json!({"properties": {"a": schema}}));
        assert!(with(json!({"type": "number", "x-mcp-header": "A"})).is_err());
        assert!(with(json!({"type": "string", "x-mcp-header": "A b"})).is_err());
        assert!(with(json!({"type": "array", "items": {"type": "string", "x-mcp-header": "A"}})).is_err());
        assert!(with(json!({"anyOf": [{"type": "string", "x-mcp-header": "A"}]})).is_err());
        let twice = json!({"properties": {
            "a": {"type": "string", "x-mcp-header": "A"}, "b": {"type": "string", "x-mcp-header": "a"},
        }});
        assert!(mirrored(&twice).is_err());
        assert!(mirrored(&json!({"properties": {"a": {"default": {"x-mcp-header": 1}}}})).unwrap().is_empty());
    }
}
