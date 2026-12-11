use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{JsonValue, ReadOp, parse_json};

use crate::mcp_args::{
    RpcErr, opt_bool, opt_line_range_selectors, opt_str, split_read_target_string,
};

pub(crate) fn collect_read_targets(
    args: &BTreeMap<String, JsonValue>,
    cwd: &Path,
) -> Result<(Vec<String>, bool), RpcErr> {
    let mut base = Vec::new();
    let mut full_override = false;

    for key in ["targets", "paths", "files", "filesOrDirs"] {
        collect_target_list(args, key, cwd, &[], &mut base, &mut full_override)?;
    }
    if let Some(scalar) = opt_str(
        args,
        &["path", "filePath", "fileOrDir", "file", "dir", "target", "inputPath", "source"],
    )? {
        base.extend(split_read_target_string(&scalar, cwd));
    }
    let mut range_targets = Vec::new();
    let inherited =
        collect_target_list(args, "ranges", cwd, &base, &mut range_targets, &mut full_override)?;
    if inherited {
        return Ok((range_targets, full_override));
    }
    base.extend(range_targets);
    Ok((base, full_override))
}

fn collect_target_list(
    args: &BTreeMap<String, JsonValue>,
    key: &str,
    cwd: &Path,
    fallback_paths: &[String],
    out: &mut Vec<String>,
    full_override: &mut bool,
) -> Result<bool, RpcErr> {
    let Some(val) = args.get(key) else { return Ok(false) };
    if matches!(val, JsonValue::Null) {
        return Ok(false);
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
                    .ok_or_else(|| (-32602, format!("Invalid JSON array in '{key}'")))?;
                &owned_arr
            } else {
                out.extend(split_read_target_string(s, cwd));
                return Ok(false);
            }
        }
        _ => return Err((-32602, format!("Invalid type for '{key}': expected array or string"))),
    };
    let mut used_fallback = false;
    for item in items {
        match item {
            JsonValue::String(s) => out.extend(split_read_target_string(s, cwd)),
            JsonValue::Object(obj) => {
                let explicit = opt_str(obj, &["path", "filePath", "target", "file"])?
                    .filter(|s| !s.trim().is_empty());
                let paths_for_item: Vec<String> = match explicit {
                    Some(p) => vec![p],
                    None if key == "ranges" && !fallback_paths.is_empty() => {
                        used_fallback = true;
                        fallback_paths.to_vec()
                    }
                    None => {
                        return Err((-32602, format!("Target object in '{key}' must specify 'path'")));
                    }
                };
                if opt_bool(obj, &["full"])? == Some(true) {
                    *full_override = true;
                }
                let sym = opt_str(obj, &["symbol", "selector"])?.filter(|s| !s.trim().is_empty());
                let lrs = if sym.is_none() { opt_line_range_selectors(obj)? } else { Vec::new() };
                let is_out = opt_bool(obj, &["outline"])? == Some(true);
                for p in paths_for_item {
                    if let Some(ref s) = sym {
                        out.push(format!("{p}:{s}"));
                    } else if !lrs.is_empty() {
                        for lr in &lrs {
                            out.push(format!("{p}:{lr}"));
                        }
                    } else if is_out {
                        out.push(format!("{p}:outline"));
                    } else {
                        out.push(p);
                    }
                }
            }
            _ => {
                return Err((-32602, format!("Invalid null or non-string/object element in '{key}'")));
            }
        }
    }
    Ok(used_fallback)
}

pub(crate) fn extract_files_only_filter(op: &mut ReadOp, cwd: &Path) {
    if !op.files_only || op.search.is_some() || op.targets.len() != 1 {
        return;
    }
    let raw = op.targets[0].clone();
    if raw.contains("..") || Path::new(&raw).is_absolute() || cwd.join(&raw).exists() {
        return;
    }
    if !raw.contains('/') && !raw.contains('\\') {
        op.targets.clear();
        op.search = Some(raw);
    } else if raw.contains('*') || raw.contains('?') || raw.contains('[') {
        let norm = raw.replace('\\', "/");
        let parts: Vec<&str> = norm
            .split('/')
            .take_while(|s| !s.contains('*') && !s.contains('?') && !s.contains('['))
            .collect();
        let prefix = if parts.is_empty() { ".".to_string() } else { parts.join("/") };
        if cwd.join(&prefix).is_dir() {
            op.targets.clear();
            if prefix != "." {
                op.targets.push(prefix);
            }
            op.search = Some(raw);
        }
    }
}
