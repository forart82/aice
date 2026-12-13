use std::collections::BTreeMap;
use std::path::Path;

use crate::json::{JsonValue, parse_json};

pub(crate) fn parse_jsonc_object_file(
    path: &Path,
    allow_comments: bool,
) -> Result<BTreeMap<String, JsonValue>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let trimmed_bom = raw.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
    let content = if allow_comments {
        strip_jsonc_comments_checked(trimmed_bom)
            .map_err(|e| format!("Failed to parse {}: {e}", path.display()))?
    } else {
        trimmed_bom.to_string()
    };
    let val = parse_json(&content)
        .map_err(|e| format!("Failed to parse {}: {e}", path.display()))?;
    val.as_object()
        .cloned()
        .ok_or_else(|| format!("Invalid {}: root JSON value must be an object", path.display()))
}

pub fn strip_jsonc_comments(input: &str) -> String {
    strip_jsonc_comments_inner(input, false).unwrap_or_default()
}

pub fn strip_jsonc_comments_checked(input: &str) -> Result<String, String> {
    strip_jsonc_comments_inner(input, true)
}

fn strip_jsonc_comments_inner(input: &str, fail_on_unclosed: bool) -> Result<String, String> {
    let input = input.trim_start_matches('\u{FEFF}');
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let (mut i, mut in_str) = (0, false);
    while i < chars.len() {
        if in_str {
            out.push(chars[i]);
            if chars[i] == '\\' && i + 1 < chars.len() {
                i += 1;
                out.push(chars[i]);
            } else if chars[i] == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if chars[i] == '"' {
            in_str = true;
            out.push('"');
            i += 1;
        } else if chars[i] == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' && chars[i] != '\r' {
                i += 1;
            }
        } else if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            if i + 1 < chars.len() {
                i += 2;
            } else if fail_on_unclosed {
                return Err("unterminated block comment".to_string());
            } else {
                break;
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    Ok(out)
}
