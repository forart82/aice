use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{JsonValue, split_target_selector_in_dir};

pub type RpcErr = (i64, String);

pub(crate) fn with_valid_keys(err: RpcErr, valid_keys: &str) -> RpcErr {
    let (code, msg) = err;
    if code != -32602 || msg.contains("Valid keys:") {
        return (code, msg);
    }
    let sep = if msg.ends_with('.') { " " } else { ". " };
    (code, format!("{msg}{sep}Valid keys: {valid_keys}."))
}

pub(crate) fn format_unknown_keys(
    tool: &str,
    unknown: &[&str],
    valid_keys: &str,
    hint_fn: fn(&str) -> Option<&'static str>,
) -> RpcErr {
    let quoted: Vec<String> = unknown.iter().map(|k| format!("\"{k}\"")).collect();
    let mut hints: Vec<&'static str> = Vec::new();
    for &k in unknown {
        if let Some(h) = hint_fn(k) && !hints.contains(&h) {
            hints.push(h);
        }
    }
    let tail = if hints.is_empty() { String::new() } else { format!(" Hint: {}.", hints.join("; ")) };
    (-32602, format!("Unknown argument(s) for {tool}: {}. Valid keys: {valid_keys}.{tail}", quoted.join(", ")))
}

pub fn opt_str(map: &BTreeMap<String, JsonValue>, keys: &[&str]) -> Result<Option<String>, RpcErr> {
    for &k in keys {
        if let Some(v) = map.get(k) {
            return match v {
                JsonValue::String(s) => Ok(Some(s.clone())),
                JsonValue::Null => Ok(None),
                _ => Err((-32602, format!("Expected string for '{k}'"))),
            };
        }
    }
    Ok(None)
}

pub fn opt_bool(map: &BTreeMap<String, JsonValue>, keys: &[&str]) -> Result<Option<bool>, RpcErr> {
    for &k in keys {
        if let Some(v) = map.get(k) {
            return match v {
                JsonValue::Bool(b) => Ok(Some(*b)),
                JsonValue::Null => Ok(None),
                _ => Err((-32602, format!("Expected boolean for '{k}'"))),
            };
        }
    }
    Ok(None)
}

pub fn opt_usize(map: &BTreeMap<String, JsonValue>, keys: &[&str]) -> Result<Option<usize>, RpcErr> {
    for &k in keys {
        if let Some(v) = map.get(k) {
            return match v {
                JsonValue::Null => Ok(None),
                _ => {
                    let f = v
                        .as_f64()
                        .filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0)
                        .ok_or_else(|| (-32602, format!("Expected non-negative integer for '{k}'")))?;
                    if f > usize::MAX as f64 {
                        return Err((-32602, format!("Integer overflow for '{k}'")));
                    }
                    let n = v.as_u64().ok_or_else(|| (-32602, format!("Integer overflow for '{k}'")))?;
                    usize::try_from(n).map(Some).map_err(|_| (-32602, format!("Integer overflow for '{k}'")))
                }
            };
        }
    }
    Ok(None)
}

fn has_unquoted_nonregex_whitespace(s: &str) -> bool {
    let bytes = s.as_bytes();
    let (mut i, mut start) = (0, 0);
    let (mut quote, mut in_regex, mut in_class) = (None, false, false);
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else if in_regex {
            match b {
                b'\\' => {
                    i += 2;
                    continue;
                }
                b'[' if !in_class => in_class = true,
                b']' if in_class => in_class = false,
                b'/' if !in_class => in_regex = false,
                _ => {}
            }
        } else if b == b'\'' || b == b'"' {
            quote = Some(b);
        } else if b == b'/' && bytes[start..i].iter().all(|c| c.is_ascii_whitespace()) {
            in_regex = true;
        } else if b == b',' {
            start = i + 1;
        } else if b.is_ascii_whitespace() {
            return true;
        }
        i += 1;
    }
    false
}

pub fn split_read_target_string(raw: &str, cwd: &Path) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if cwd.join(trimmed).exists() {
        return vec![trimmed.to_string()];
    }
    let (base, sel) = split_target_selector_in_dir(trimmed, cwd);
    if !base.is_empty()
        && cwd.join(base).exists()
        && sel.is_none_or(|s| !has_unquoted_nonregex_whitespace(s))
    {
        return vec![trimmed.to_string()];
    }
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut in_regex = false;
    let mut in_class = false;
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == '\\' && i + 1 < chars.len() {
                cur.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if in_regex {
            cur.push(ch);
            if ch == '\\' && i + 1 < chars.len() {
                cur.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == '[' && !in_class {
                in_class = true;
            } else if ch == ']' && in_class {
                in_class = false;
            } else if ch == '/' && !in_class {
                in_regex = false;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '/' && (cur.ends_with(':') || cur.ends_with('#') || cur.ends_with(',')) {
            in_regex = true;
            cur.push(ch);
        } else if ch.is_ascii_whitespace() {
            if !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
        i += 1;
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

fn parse_pos_usize(v: &JsonValue, key: &str) -> Result<usize, RpcErr> {
    let f = v.as_f64().filter(|n| n.is_finite() && *n >= 1.0 && n.fract() == 0.0)
        .ok_or_else(|| (-32602, format!("Expected positive integer in '{key}'")))?;
    if f > usize::MAX as f64 { return Err((-32602, format!("Integer overflow in '{key}'"))); }
    usize::try_from(v.as_u64().ok_or_else(|| (-32602, format!("Invalid integer in '{key}'")))?)
        .map_err(|_| (-32602, format!("Integer overflow in '{key}'")))
}

pub(crate) fn parse_range_pair_array(arr: &[JsonValue], key: &str) -> Result<String, RpcErr> {
    if arr.len() != 2 { return Err((-32602, format!("Invalid '{key}' line range (expected [start, end])"))); }
    let s = parse_pos_usize(&arr[0], key)?;
    let e = parse_pos_usize(&arr[1], key)?;
    if e < s { return Err((-32602, format!("Invalid '{key}' line range: end ({e}) < start ({s})"))); }
    Ok(format!("L{s}-L{e}"))
}

fn normalize_lines_str(raw: &str) -> Result<Option<String>, ()> {
    let s = raw.trim();
    if s.is_empty() { return Ok(None); }
    let clean = s.replace("..", "-").replace(':', "-");
    if let Some((a, b)) = clean.split_once('-') {
        let a = a.trim().trim_start_matches(['L', 'l']);
        let b = b.trim().trim_start_matches(['L', 'l']);
        if !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit())
            && let (Ok(sa), Ok(sb)) = (a.parse::<usize>(), b.parse::<usize>()) && sa >= 1 && sb >= sa
        {
            return Ok(Some(format!("L{sa}-L{sb}")));
        }
        return Err(());
    }
    let single = clean.trim_start_matches(['L', 'l']);
    if !single.is_empty() && single.bytes().all(|c| c.is_ascii_digit())
        && let Ok(n) = single.parse::<usize>() && n >= 1
    {
        return Ok(Some(format!("L{n}-L{n}")));
    }
    Err(())
}

fn parse_range_str_list(raw: &str, k: &str) -> Result<Vec<String>, RpcErr> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        match normalize_lines_str(part) {
            Ok(Some(norm)) => out.push(norm),
            Ok(None) => {}
            Err(()) => return Err((-32602, format!("Invalid '{k}' line range '{part}' (expected \"1-50\" or [start, end])"))),
        }
    }
    Ok(out)
}

fn format_checked_start_end(start: Option<usize>, end: Option<usize>, key: &str) -> Result<Vec<String>, RpcErr> {
    match (start, end) {
        (Some(0), _) | (_, Some(0)) => Err((-32602, format!("Invalid '{key}' line 0 (expected >= 1)"))),
        (Some(s), Some(e)) if e < s => Err((-32602, format!("Invalid '{key}' line range: start={s}, end={e}"))),
        (Some(s), Some(e)) => Ok(vec![format!("L{s}-L{e}")]),
        (Some(s), None) => Ok(vec![format!("L{s}-L{s}")]),
        (None, Some(e)) => Ok(vec![format!("L1-L{e}")]),
        (None, None) => Ok(Vec::new()),
    }
}

fn parse_single_range_item(v: &JsonValue, k: &str) -> Result<Vec<String>, RpcErr> {
    match v {
        JsonValue::String(s) => parse_range_str_list(s, k),
        JsonValue::Array(arr) if arr.len() == 2 && arr[0].as_f64().is_some() => Ok(vec![parse_range_pair_array(arr, k)?]),
        JsonValue::Array(arr) if arr.len() == 1 && arr[0].as_f64().is_some() => Ok(vec![format!("L{0}-L{0}", parse_pos_usize(&arr[0], k)?)]),
        JsonValue::Object(obj) => {
            let start = opt_usize(obj, &["startLine", "start_line", "start", "from"])?;
            let end = opt_usize(obj, &["endLine", "end_line", "end", "to"])?;
            if start.is_none() && end.is_none() { opt_line_range_selectors(obj) } else { format_checked_start_end(start, end, k) }
        }
        JsonValue::Number(_) => Ok(vec![format!("L{0}-L{0}", parse_pos_usize(v, k)?)]),
        _ => Err((-32602, format!("Invalid '{k}' line range (expected \"1-50\" or [start, end])"))),
    }
}

pub fn opt_line_range_selectors(map: &BTreeMap<String, JsonValue>) -> Result<Vec<String>, RpcErr> {
    for &k in &["lines", "lineRange", "line_range", "range"] {
        let Some(v) = map.get(k) else { continue };
        return match v {
            JsonValue::Null => Ok(Vec::new()),
            JsonValue::String(s) => parse_range_str_list(s, k),
            JsonValue::Array(arr) => {
                if arr.is_empty() { return Ok(Vec::new()); }
                let all_nums = arr.iter().all(|x| x.as_f64().is_some());
                if all_nums {
                    if arr.len() == 2 { return Ok(vec![parse_range_pair_array(arr, k)?]); }
                    if arr.len() == 1 { return Ok(vec![format!("L{0}-L{0}", parse_pos_usize(&arr[0], k)?)]); }
                    return Err((-32602, format!("Invalid '{k}' line range (expected \"1-50\" or [start, end])")));
                }
                let mut out = Vec::new();
                for item in arr {
                    if item.as_f64().is_some() {
                        return Err((-32602, format!("Invalid '{k}' line range (expected \"1-50\" or [start, end])")));
                    }
                    out.extend(parse_single_range_item(item, k)?);
                }
                Ok(out)
            }
            JsonValue::Object(_) | JsonValue::Number(_) => parse_single_range_item(v, k),
            _ => Err((-32602, format!("Invalid '{k}' line range (expected \"1-50\" or [start, end])"))),
        };
    }
    let start = opt_usize(map, &["startLine", "start_line", "start", "from"])?;
    let end = opt_usize(map, &["endLine", "end_line", "end", "to"])?;
    format_checked_start_end(start, end, "ranges")
}
