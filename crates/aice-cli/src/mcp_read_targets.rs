use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{JsonValue, parse_json, split_target_selector_in_dir};

use crate::mcp_args::{
    RpcErr, format_unknown_keys, opt_line_range_selectors, opt_str, split_read_target_string,
};
use crate::mcp_map_read::{READ_VALID_KEYS, suggest_read_key_hint};

const KNOWN_PATH_OBJ_KEYS: &[&str] = &[
    "path", "symbol", "lines", "lineRange", "line_range", "range", "startLine", "start_line",
    "start", "from", "endLine", "end_line", "end", "to",
];

pub(crate) fn collect_read_targets(
    args: &BTreeMap<String, JsonValue>,
    cwd: &Path,
) -> Result<Vec<String>, RpcErr> {
    let mut out = Vec::new();
    collect_paths_arg(args, cwd, &mut out)?;
    if let Some(scalar) = opt_str(args, &["path"])? {
        out.extend(split_read_target_string(&scalar, cwd));
    }
    Ok(out)
}

fn collect_paths_arg(
    args: &BTreeMap<String, JsonValue>,
    cwd: &Path,
    out: &mut Vec<String>,
) -> Result<(), RpcErr> {
    let Some(val) = args.get("paths") else {
        return Ok(());
    };
    if matches!(val, JsonValue::Null) {
        return Ok(());
    }
    let owned_arr;
    let items: &[JsonValue] = match val {
        JsonValue::Array(arr) => arr.as_slice(),
        JsonValue::String(s) => {
            let trimmed = s.trim_start_matches('\u{FEFF}').trim();
            if trimmed.starts_with('[') {
                owned_arr = parse_json(trimmed)
                    .ok()
                    .and_then(|v| v.as_array().map(|a| a.to_vec()))
                    .ok_or_else(|| (-32602, "Invalid JSON array in 'paths'".to_string()))?;
                &owned_arr
            } else {
                out.extend(split_read_target_string(s, cwd));
                return Ok(());
            }
        }
        _ => return Err((-32602, "Invalid type for 'paths': expected array or string".to_string())),
    };
    for item in items {
        match item {
            JsonValue::String(s) => {
                let parts = split_read_target_string(s, cwd);
                if parts.len() > 1 && !s.contains(['"', '\'']) {
                    let first_base = split_target_selector_in_dir(&parts[0], cwd).0;
                    if !cwd.join(first_base).exists() {
                        out.push(s.trim().to_string());
                        continue;
                    }
                }
                out.extend(parts);
            }
            JsonValue::Object(obj) => {
                let unknown: Vec<&str> = obj
                    .keys()
                    .map(String::as_str)
                    .filter(|k| !KNOWN_PATH_OBJ_KEYS.contains(k))
                    .collect();
                if !unknown.is_empty() {
                    return Err(format_unknown_keys(
                        "aice_read paths[] item",
                        &unknown,
                        READ_VALID_KEYS,
                        suggest_read_key_hint,
                    ));
                }
                let path = opt_str(obj, &["path"])?
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        (
                            -32602,
                            "Target object in 'paths' must specify 'path' (e.g. {\"path\":\"src/lib.rs\"})"
                                .to_string(),
                        )
                    })?;
                let sym = opt_str(obj, &["symbol"])?.filter(|s| !s.trim().is_empty());
                let lrs = if sym.is_none() { opt_line_range_selectors(obj)? } else { Vec::new() };
                if let Some(ref s) = sym {
                    out.push(format!("{path}:{s}"));
                } else if !lrs.is_empty() {
                    for lr in &lrs {
                        out.push(format!("{path}:{lr}"));
                    }
                } else {
                    out.push(path);
                }
            }
            _ => return Err((-32602, "Invalid null or non-string/object element in 'paths'".to_string())),
        }
    }
    Ok(())
}

pub(crate) fn all_targets_are_bare_dirs(targets: &[String], cwd: &Path) -> bool {
    !targets.is_empty()
        && targets.iter().all(|t| {
            let trimmed = t.trim();
            if trimmed.is_empty() || trimmed.contains(['*', '?', '[']) {
                return false;
            }
            let (base, sel) = split_target_selector_in_dir(trimmed, cwd);
            if sel.is_some() || base.is_empty() {
                return false;
            }
            let p = Path::new(base);
            let abs = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
            abs.is_dir()
        })
}

pub(crate) fn normalize_dir_files_targets(targets: &mut [String], cwd: &Path) -> bool {
    if targets.is_empty() {
        return false;
    }
    let mut saw_files_sel = false;
    let mut stripped: Vec<Option<String>> = Vec::with_capacity(targets.len());
    for t in targets.iter() {
        let trimmed = t.trim();
        if trimmed.is_empty() || trimmed.contains(['*', '?', '[']) {
            return false;
        }
        let (base, sel) = split_target_selector_in_dir(trimmed, cwd);
        if base.is_empty() {
            return false;
        }
        let p = Path::new(base);
        let abs = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
        if !abs.is_dir() {
            return false;
        }
        match sel {
            None => stripped.push(None),
            Some(s) if s.trim().eq_ignore_ascii_case("files") => {
                saw_files_sel = true;
                stripped.push(Some(base.to_string()));
            }
            Some(_) => return false,
        }
    }
    if !saw_files_sel {
        return false;
    }
    for (slot, repl) in targets.iter_mut().zip(stripped) {
        if let Some(clean) = repl {
            *slot = clean;
        }
    }
    true
}

pub(crate) fn extract_glob_dir_prefix(raw: &str, cwd: &Path) -> Option<String> {
    if raw.contains("..") || Path::new(raw).is_absolute() {
        return None;
    }
    let norm = raw.replace('\\', "/");
    let parts: Vec<&str> = norm
        .split('/')
        .take_while(|s| !s.contains(['*', '?', '[', '{']))
        .collect();
    if parts.is_empty() {
        return None;
    }
    let candidate = parts.join("/");
    (candidate != "." && cwd.join(&candidate).is_dir()).then_some(candidate)
}
