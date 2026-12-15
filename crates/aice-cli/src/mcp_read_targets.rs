use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{JsonValue, ReadOp, parse_json, split_target_selector_in_dir};

use crate::mcp_args::{
    RpcErr, opt_bool, opt_line_range_selectors, opt_str, parse_range_pair_array,
    split_read_target_string,
};

fn parse_strict_range_str(raw: &str) -> Option<Result<String, RpcErr>> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('-') {
        let num = rest.trim().trim_start_matches(['L', 'l']);
        if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
            return match num.parse::<usize>() {
                Ok(n) if n >= 1 => Some(Ok(format!("L1-L{n}"))),
                _ => Some(Err((-32602, format!("Invalid line range '{raw}' (expected 1-based N >= 1)")))),
            };
        }
        return (!rest.contains(['/', '\\', '.', '#'])).then(|| Err((-32602, format!("Invalid line range '{raw}' (expected -N with integer N >= 1)"))));
    }
    let clean = trimmed.replace("..", "-").replace(':', "-");
    let (a_raw, b_raw) = clean.split_once('-')?;
    let a = a_raw.trim().trim_start_matches(['L', 'l']);
    let b = b_raw.trim().trim_start_matches(['L', 'l']);
    if a.is_empty() || b.is_empty() || !a.chars().all(|c| c.is_ascii_digit()) || !b.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let Ok(s) = a.parse::<usize>() else { return Some(Err((-32602, "Line range overflow".into()))); };
    let Ok(e) = b.parse::<usize>() else { return Some(Err((-32602, "Line range overflow".into()))); };
    if s == 0 || e < s {
        return Some(Err((-32602, format!("Invalid line range '{raw}' (expected 1-based start <= end)"))));
    }
    Some(Ok(format!("L{s}-L{e}")))
}

const RANGE_OBJECT_SCHEMA_KEYS: &[&str] = &[
    "path", "filePath", "target", "file", "symbol", "selector", "lines", "lineRange", "line_range",
    "range", "startLine", "start_line", "start", "from", "endLine", "end_line", "end", "to",
    "outline", "full",
];

fn parse_file_keyed_range_val(val: &JsonValue) -> Result<Vec<String>, RpcErr> {
    match val {
        JsonValue::Array(arr) if arr.first().is_some_and(|x| x.as_f64().is_some()) => Ok(vec![parse_range_pair_array(arr, "ranges")?]),
        JsonValue::Array(arr) if !arr.is_empty() => arr.iter().try_fold(Vec::new(), |mut out, item| {
            out.extend(parse_file_keyed_range_val(item)?);
            Ok(out)
        }),
        JsonValue::String(s) => match parse_strict_range_str(s) {
            Some(res) => Ok(vec![res?]),
            None => Err((-32602, format!("Invalid line range '{s}' in file-keyed 'ranges'"))),
        },
        JsonValue::Object(sub) => {
            let lrs = opt_line_range_selectors(sub)?;
            if lrs.is_empty() { return Err((-32602, "Empty range object in file-keyed 'ranges'".into())); }
            Ok(lrs)
        }
        _ => Err((-32602, "Invalid range value in file-keyed 'ranges' (expected [start, end] or \"start-end\")".into())),
    }
}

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
        JsonValue::Object(_) if key == "ranges" => {
            owned_arr = vec![val.clone()];
            &owned_arr
        }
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
            JsonValue::String(s) => {
                if key == "ranges"
                    && !fallback_paths.is_empty()
                    && !s.contains(['#', '/', '\\'])
                    && !cwd.join(s.trim()).exists()
                    && let Some(range_res) = parse_strict_range_str(s)
                {
                    let lr = range_res?;
                    used_fallback = true;
                    for p in fallback_paths {
                        out.push(format!("{p}:{lr}"));
                    }
                    continue;
                }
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
            JsonValue::Array(pair) if key == "ranges" => {
                if fallback_paths.is_empty() {
                    return Err((-32602, "Target array element in 'ranges' must specify 'path'".to_string()));
                }
                let lr = parse_range_pair_array(pair, "ranges")?;
                used_fallback = true;
                for p in fallback_paths {
                    out.push(format!("{p}:{lr}"));
                }
            }
            JsonValue::Object(obj) => {
                if key == "ranges"
                    && !obj.is_empty()
                    && !obj.keys().any(|k| RANGE_OBJECT_SCHEMA_KEYS.contains(&k.as_str()))
                    && obj.keys().all(|k| {
                        let t = k.trim();
                        !t.is_empty() && (t.contains(['/', '\\', '.']) || cwd.join(t).exists())
                    })
                {
                    for (file_key, range_val) in obj {
                        for lr in parse_file_keyed_range_val(range_val)? {
                            out.push(format!("{}:{lr}", file_key.trim()));
                        }
                    }
                    continue;
                }
                let explicit = opt_str(obj, &["path", "filePath", "target", "file"])?
                    .filter(|s| !s.trim().is_empty());
                let has_explicit = explicit.is_some();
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
                if opt_bool(obj, &["full"])? == Some(true) { *full_override = true; }
                let sym = opt_str(obj, &["symbol", "selector"])?.filter(|s| !s.trim().is_empty());
                let lrs = if sym.is_none() { opt_line_range_selectors(obj)? } else { Vec::new() };
                let is_out = opt_bool(obj, &["outline"])? == Some(true);
                if key == "ranges" && !has_explicit && sym.is_none() && lrs.is_empty() && !is_out {
                    return Err((-32602, "Target object in 'ranges' must specify a range, symbol, or path".to_string()));
                }
                for p in paths_for_item {
                    if let Some(ref s) = sym { out.push(format!("{p}:{s}")); }
                    else if !lrs.is_empty() { lrs.iter().for_each(|lr| out.push(format!("{p}:{lr}"))); }
                    else if is_out { out.push(format!("{p}:outline")); }
                    else { out.push(p); }
                }
            }
            _ => return Err((-32602, format!("Invalid null or non-string/object element in '{key}'"))),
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

pub(crate) fn parse_ext_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

pub(crate) fn ext_glob_from_list(exts: &[String]) -> Option<String> {
    match exts.len() {
        0 => None,
        1 => Some(format!("*.{}", exts[0])),
        _ => Some(format!("*.{{{}}}", exts.join(","))),
    }
}

fn intersect_glob_with_ext(glob: &str, exts: &[String], cwd: &Path) -> String {
    let g = glob.trim();
    let Some(eg) = ext_glob_from_list(exts) else { return g.to_string(); };
    if g.ends_with("/**") { return format!("{}/{eg}", g.trim_end_matches('/')); }
    if g.ends_with("/*") { return format!("{}{eg}", g.trim_end_matches('*')); }
    if g.ends_with('/') || (!g.contains(['*', '?', '[']) && cwd.join(g).is_dir()) {
        return format!("{}/**/{eg}", g.trim_end_matches('/'));
    }
    let last_slash = g.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let (prefix, last) = (&g[..last_slash], &g[last_slash..]);
    let ext_suffix = if exts.len() == 1 { format!(".{}", exts[0]) } else { format!(".{{{}}}", exts.join(",")) };
    if let Some(dot_rel) = last.rfind('.') {
        let stem = &last[..dot_rel];
        let tail = &last[dot_rel + 1..];
        if tail == "*" {
            return format!("{prefix}{stem}{ext_suffix}");
        }
        let inner = tail.strip_prefix('{').and_then(|s| s.strip_suffix('}')).unwrap_or(tail);
        if !inner.contains(['*', '?', '[']) {
            let kept: Vec<String> = inner
                .split(',')
                .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| exts.iter().any(|x| x == e))
                .collect();
            return if let Some(keg) = ext_glob_from_list(&kept) {
                format!("{prefix}{stem}{}", keg.trim_start_matches('*'))
            } else {
                "*.__aice_empty_ext__".to_string()
            };
        }
    }
    format!("{g}{ext_suffix}")
}

pub(crate) fn merge_glob_and_ext(glob: Option<&str>, ext: Option<&str>, cwd: &Path) -> Vec<String> {
    let exts = ext.map(parse_ext_list).unwrap_or_default();
    match (glob.map(str::trim).filter(|s| !s.is_empty()), exts.is_empty()) {
        (Some(g), false) => vec![intersect_glob_with_ext(g, &exts, cwd)],
        (Some(g), true) => vec![g.to_string()],
        (None, false) => ext_glob_from_list(&exts).into_iter().collect(),
        (None, true) => Vec::new(),
    }
}
