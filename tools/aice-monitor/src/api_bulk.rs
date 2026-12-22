use std::collections::BTreeMap;

use aice_governance::{JsonValue, escape_json_str};
use aice_telemetry::{BulkSolveResult, BulkSolveScope};

use crate::api_format::parse_window_str;
use crate::config::is_loopback_host;
use crate::http::HttpRequest;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BulkSolveRequest {
    pub before_version: String,
    pub scope: BulkSolveScope,
    pub before_ts_ms: Option<u64>,
    pub note: Option<String>,
}

pub fn parse_bulk_solve_body(map: &BTreeMap<String, JsonValue>) -> Result<BulkSolveRequest, String> {
    let raw_ver = map
        .get("beforeVersion")
        .or_else(|| map.get("targetVersion"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .trim();
    let clean = raw_ver.trim_start_matches(['v', 'V']);
    if clean.is_empty() {
        return Err("'beforeVersion' is required".to_string());
    }
    let hide_ephemeral = match map.get("hideEphemeral") {
        None | Some(JsonValue::Null) => true,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| "'hideEphemeral' must be a boolean".to_string())?,
    };
    let project = match map.get("project") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| "'project' must be a string".to_string())?
                .trim();
            (!s.is_empty()).then(|| s.to_string())
        }
    };
    let window_ms = match map.get("window") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| "'window' must be a string".to_string())?;
            parse_window_str(s)?
        }
    };
    let since_ms = match map.get("sinceMs").or_else(|| map.get("since_ms")) {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| "'sinceMs' must be a non-negative integer".to_string())?,
        ),
    };
    let before_ts_ms = match map.get("beforeTsMs") {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .ok_or_else(|| "'beforeTsMs' must be a non-negative integer".to_string())?,
        ),
    };
    let note = map
        .get("note")
        .or_else(|| map.get("resolutionNote"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(500).collect());

    Ok(BulkSolveRequest {
        before_version: clean.to_string(),
        scope: BulkSolveScope {
            hide_ephemeral,
            project,
            window_ms,
            since_ms,
        },
        before_ts_ms,
        note,
    })
}

pub fn format_bulk_solve_json(before_version: &str, res: &BulkSolveResult) -> String {
    let mut out = String::from("{\"ok\":true,\"beforeVersion\":");
    escape_json_str(before_version, &mut out);
    out.push_str(&format!(
        ",\"solvedCount\":{},\"skippedActiveCount\":{},\"skippedSharedCrossProjectCount\":{},\"solvedIds\":[",
        res.solved_count, res.skipped_active_count, res.skipped_shared_cross_project_count
    ));
    for (i, id) in res.solved_ids.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        escape_json_str(id, &mut out);
    }
    out.push_str("]}");
    out
}

pub fn validate_same_origin(req: &HttpRequest, bind_display: &str) -> Result<(), &'static str> {
    let expected_authority = req.header("host").unwrap_or(bind_display).trim();
    let expected_host = strip_authority_port(expected_authority);
    if !is_loopback_host(expected_host) {
        return Err("non-loopback Host header rejected");
    }
    if let Some(origin) = req.header("origin") {
        let Some(auth) = extract_url_authority(origin) else {
            return Err("cross-origin bulk-solve rejected");
        };
        if !is_loopback_host(strip_authority_port(auth))
            || !auth.eq_ignore_ascii_case(expected_authority)
        {
            return Err("cross-origin bulk-solve rejected");
        }
    } else if let Some(referer) = req.header("referer") {
        let Some(auth) = extract_url_authority(referer) else {
            return Err("cross-origin bulk-solve rejected");
        };
        if !is_loopback_host(strip_authority_port(auth))
            || !auth.eq_ignore_ascii_case(expected_authority)
        {
            return Err("cross-origin bulk-solve rejected");
        }
    }
    Ok(())
}

/// Replaces the duplicated `"projects":[...]` array inside `"globalGain"` with `[]`
/// using a string/escape/depth-aware scan, keeping top-level `"projects"` intact.
pub fn slim_global_gain_projects_json(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let Some(gg_key) = raw.find("\"globalGain\"") else {
        return raw.to_string();
    };
    let mut i = gg_key + "\"globalGain\"".len();
    while i < bytes.len() && bytes[i] != b'{' {
        i += 1;
    }
    if i >= bytes.len() {
        return raw.to_string();
    }
    i += 1;
    let (mut brace_depth, mut bracket_depth) = (1usize, 0usize);
    while i < bytes.len() && brace_depth > 0 {
        match bytes[i] {
            b'"' => {
                let start = i;
                i = skip_json_string(bytes, i);
                if brace_depth == 1 && bracket_depth == 0 && &raw[start..i] == "\"projects\"" {
                    let mut j = skip_ws(bytes, i);
                    if j < bytes.len() && bytes[j] == b':' {
                        j = skip_ws(bytes, j + 1);
                        if j < bytes.len() && bytes[j] == b'[' {
                            let end = skip_json_array(bytes, j);
                            let mut out = String::with_capacity(raw.len() - (end - j) + 2);
                            out.push_str(&raw[..j]);
                            out.push_str("[]");
                            out.push_str(&raw[end..]);
                            return out;
                        }
                    }
                }
            }
            b'{' => { brace_depth += 1; i += 1; }
            b'}' => { brace_depth -= 1; i += 1; }
            b'[' => { bracket_depth += 1; i += 1; }
            b']' => { bracket_depth = bracket_depth.saturating_sub(1); i += 1; }
            _ => { i += 1; }
        }
    }
    raw.to_string()
}

fn extract_url_authority(url: &str) -> Option<&str> {
    let rest = url
        .trim()
        .strip_prefix("http://")
        .or_else(|| url.trim().strip_prefix("https://"))?;
    let auth = rest.split('/').next().unwrap_or("");
    (!auth.is_empty()).then_some(auth)
}

fn strip_authority_port(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        return &rest[..end];
    }
    authority.split(':').next().unwrap_or(authority)
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn skip_json_string(bytes: &[u8], mut i: usize) -> usize {
    i += 1;
    let mut escaped = false;
    while i < bytes.len() {
        if escaped {
            escaped = false;
        } else if bytes[i] == b'\\' {
            escaped = true;
        } else if bytes[i] == b'"' {
            return i + 1;
        }
        i += 1;
    }
    i
}

fn skip_json_array(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => i = skip_json_string(bytes, i),
            b'[' => { depth += 1; i += 1; }
            b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::slim_global_gain_projects_json;
    use aice_governance::{JsonValue, parse_json};

    #[test]
    fn slim_handles_escaped_brackets_and_preserves_top_level_projects() {
        let raw = r#"{"globalGain":{"totalOperations":4,"nested":{"projects":["keep"]},"projects":[{"projectRoot":"/a/b\"][c","arr":[1,[2,3]]}],"problemCounts":{"open":1}},"projects":[{"projectRoot":"/a/b"}]}"#;
        let slim = slim_global_gain_projects_json(raw);
        let parsed = parse_json(&slim).expect("valid JSON after slimming");
        let root = parsed.as_object().unwrap();
        let gg = root.get("globalGain").and_then(JsonValue::as_object).unwrap();
        assert_eq!(gg.get("projects").and_then(JsonValue::as_array).map(<[JsonValue]>::len), Some(0));
        assert_eq!(
            gg.get("nested")
                .and_then(JsonValue::as_object)
                .and_then(|n| n.get("projects"))
                .and_then(JsonValue::as_array)
                .map(<[JsonValue]>::len),
            Some(1),
            "nested projects inside child object must not be touched"
        );
        assert_eq!(root.get("projects").and_then(JsonValue::as_array).map(<[JsonValue]>::len), Some(1));
    }
}
