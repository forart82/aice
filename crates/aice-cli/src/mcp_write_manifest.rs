use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aice_governance::heredoc_targets::is_hunk_fence_line;
use aice_governance::{JsonValue, parse_json, split_target_selector_in_dir};

use crate::cmd_write_quotes::normalize_quoted_heredoc_headers;
use crate::mcp_args::RpcErr;

const NULL_ITEM_ERR: &str = "Invalid null or non-object item in splice 'files'/'batch'/'edits' array. Provide valid edit objects or a flat === <file>:<selector> === heredoc stream in 'code'.";

pub(crate) fn parse_manifest_arg(
    args: &BTreeMap<String, JsonValue>,
    key: &str,
    auto_create: bool,
    default_file: Option<&Path>,
    cwd: &Path,
) -> Result<Option<String>, RpcErr> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if matches!(val, JsonValue::Null) {
        return Ok(None);
    }
    let mut parsed = match val {
        JsonValue::Array(_) | JsonValue::Object(_) => val.clone(),
        JsonValue::String(s) => {
            let t = s.trim_start_matches('\u{FEFF}').trim();
            if t.starts_with('[') || t.starts_with('{') {
                parse_json(t).map_err(|e| (-32602, format!("Invalid JSON in '{key}': {e}")))?
            } else if key == "batch" {
                return Ok(Some(normalize_quoted_heredoc_headers(s)));
            } else {
                return Err((-32602, format!("Expected array or JSON array string for '{key}'")));
            }
        }
        _ => return Err((-32602, format!("Expected array for '{key}'"))),
    };

    validate_and_normalize_manifest(&mut parsed, auto_create, default_file, cwd)?;
    Ok(Some(parsed.to_compact_string()))
}

fn validate_and_normalize_manifest(
    val: &mut JsonValue,
    auto_create: bool,
    default_file: Option<&Path>,
    cwd: &Path,
) -> Result<(), RpcErr> {
    let items: &mut Vec<JsonValue> = match val {
        JsonValue::Array(arr) => arr,
        JsonValue::Object(map) => ["edits", "batch", "files", "items"]
            .iter()
            .find_map(|k| if map.contains_key(*k) { Some(*k) } else { None })
            .and_then(|k| map.get_mut(k).and_then(JsonValue::as_array_mut))
            .ok_or_else(|| (-32602, NULL_ITEM_ERR.to_string()))?,
        _ => return Err((-32602, NULL_ITEM_ERR.to_string())),
    };

    for entry in items.iter_mut() {
        let Some(obj) = entry.as_object_mut() else {
            return Err((-32602, NULL_ITEM_ERR.to_string()));
        };
        if let Some(nested) = obj.get("edits")
            && !matches!(nested, JsonValue::Null)
        {
            let Some(arr) = nested.as_array() else {
                return Err((-32602, NULL_ITEM_ERR.to_string()));
            };
            if arr.iter().any(|sub| !matches!(sub, JsonValue::Object(_))) {
                return Err((-32602, NULL_ITEM_ERR.to_string()));
            }
            continue;
        }
        if auto_create && should_auto_create(obj, default_file, cwd) {
            obj.insert("create".to_string(), JsonValue::Bool(true));
        }
    }
    Ok(())
}

fn should_auto_create(
    obj: &BTreeMap<String, JsonValue>,
    default_file: Option<&Path>,
    cwd: &Path,
) -> bool {
    let has_flag = ["create", "overwrite", "delete"]
        .iter()
        .any(|k| obj.get(*k).is_some_and(|v| !matches!(v, JsonValue::Null)));
    let has_sel = [
        "symbol", "selector", "range", "symbolSelector", "insertAfter", "insert_after",
        "insertBefore", "insert_before",
    ]
    .iter()
    .any(|k| obj.get(*k).and_then(JsonValue::as_str).is_some_and(|s| !s.is_empty()));
    let has_payload = [
        "code", "aice", "newAiceCode", "template", "snippet", "content", "replacement", "body",
    ]
    .iter()
    .any(|k| obj.get(*k).and_then(JsonValue::as_str).is_some());
    if has_flag || has_sel || !has_payload {
        return false;
    }
    let raw_p = ["filePath", "file", "path", "file_path", "target"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(JsonValue::as_str));
    let target_buf: Option<PathBuf> = match raw_p {
        Some(p) => {
            let (fp, sel) = split_target_selector_in_dir(p, cwd);
            (sel.is_none() && !fp.is_empty()).then(|| PathBuf::from(fp))
        }
        None => default_file.map(Path::to_path_buf),
    };
    target_buf.is_some_and(|p| !resolve_path(&p, cwd).exists())
}

pub(crate) fn has_hunk_block(payload: &str) -> bool {
    let mut stage = 0u8;
    for raw in payload.split('\n') {
        let t = raw.strip_suffix('\r').unwrap_or(raw).trim();
        match stage {
            0 if is_hunk_fence_line(t, b'<') => stage = 1,
            1 if is_hunk_fence_line(t, b'=') => stage = 2,
            2 if is_hunk_fence_line(t, b'>') => return true,
            _ => {}
        }
    }
    false
}

pub(crate) fn resolve_path(p: &Path, cwd: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}
