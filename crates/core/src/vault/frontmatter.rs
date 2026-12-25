use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParsedFrontmatter {
    pub raw: Option<String>,
    pub data: Option<JsonValue>,
    pub body: String,
    pub valid: bool,
    pub error: Option<String>,
    pub title: Option<String>,
}

/// Parses leading YAML frontmatter delimited by `---` lines.
/// Never panics: malformed YAML or non-mapping documents return `valid: false`
/// while preserving `raw` and `body` for graceful fallback.
pub fn parse_frontmatter(content: &str) -> ParsedFrontmatter {
    let stripped = content.strip_prefix('\u{feff}').unwrap_or(content);

    let (after_open, rest_offset) = if let Some(rest) = stripped.strip_prefix("---\r\n") {
        (rest, 5)
    } else if let Some(rest) = stripped.strip_prefix("---\n") {
        (rest, 4)
    } else {
        return ParsedFrontmatter {
            raw: None,
            data: None,
            body: content.to_string(),
            valid: true,
            error: None,
            title: None,
        };
    };

    let mut line_start = 0usize;
    let mut closing: Option<(usize, usize)> = None;
    for chunk in after_open.split_inclusive('\n') {
        let trimmed = chunk.trim_end_matches(&['\r', '\n'][..]);
        if trimmed == "---" {
            closing = Some((line_start, line_start + chunk.len()));
            break;
        }
        line_start += chunk.len();
    }

    let Some((raw_end, body_start)) = closing else {
        return ParsedFrontmatter {
            raw: None,
            data: None,
            body: content.to_string(),
            valid: true,
            error: None,
            title: None,
        };
    };

    let _ = rest_offset;
    let raw = after_open[..raw_end].to_string();
    let body = after_open[body_start..].to_string();

    if raw.trim().is_empty() {
        return ParsedFrontmatter {
            raw: Some(raw),
            data: Some(JsonValue::Object(serde_json::Map::new())),
            body,
            valid: true,
            error: None,
            title: None,
        };
    }

    match serde_yaml::from_str::<serde_yaml::Value>(&raw) {
        Ok(yaml_val) => {
            let json_val = yaml_to_json(yaml_val);
            match json_val {
                JsonValue::Object(ref map) => {
                    let title = map
                        .get("title")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    ParsedFrontmatter {
                        raw: Some(raw),
                        data: Some(json_val),
                        body,
                        valid: true,
                        error: None,
                        title,
                    }
                }
                _ => ParsedFrontmatter {
                    raw: Some(raw),
                    data: None,
                    body,
                    valid: false,
                    error: Some("frontmatter must be a YAML mapping".into()),
                    title: None,
                },
            }
        }
        Err(err) => ParsedFrontmatter {
            raw: Some(raw),
            data: None,
            body,
            valid: false,
            error: Some(err.to_string()),
            title: None,
        },
    }
}

fn yaml_to_json(val: serde_yaml::Value) -> JsonValue {
    match val {
        serde_yaml::Value::Null => JsonValue::Null,
        serde_yaml::Value::Bool(b) => JsonValue::Bool(b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                JsonValue::Number(i.into())
            } else if let Some(u) = n.as_u64() {
                JsonValue::Number(u.into())
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f)
                    .map(JsonValue::Number)
                    .unwrap_or(JsonValue::Null)
            } else {
                JsonValue::Null
            }
        }
        serde_yaml::Value::String(s) => JsonValue::String(s),
        serde_yaml::Value::Sequence(seq) => {
            JsonValue::Array(seq.into_iter().map(yaml_to_json).collect())
        }
        serde_yaml::Value::Mapping(map) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in map {
                let key = match k {
                    serde_yaml::Value::String(s) => s,
                    other => serde_yaml::to_string(&other)
                        .map(|s| s.trim().to_string())
                        .unwrap_or_default(),
                };
                obj.insert(key, yaml_to_json(v));
            }
            JsonValue::Object(obj)
        }
        serde_yaml::Value::Tagged(tagged) => yaml_to_json(tagged.value),
    }
}
