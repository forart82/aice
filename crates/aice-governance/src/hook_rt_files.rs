use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::hook_rt::{HookDecision, HookOutcome, make_routing};
use crate::hook_rt_cfg::{
    SEARCH_LIST_TOOLS, find_aice_config, is_exempt_path, is_expected_external_read,
    is_multimodal_or_binary, is_read_search_tool,
};
use crate::hook_rt_paths::{
    EnvFn, expand_path_str, first_str, inside_root, norm_join, norm_key, unwrap_json_str,
};
use crate::hook_rt_subagent::is_subagent_no_aice;
use crate::json::{JsonValue, parse_json};

fn extract_apply_patch_paths(inp: &BTreeMap<String, JsonValue>) -> Vec<String> {
    let txt = first_str(inp, &["patch", "input", "cmd", "command", "content", "diff"]).unwrap_or_default();
    let mut paths = Vec::new();
    for line in txt.lines() {
        let s = line.trim();
        for pfx in ["*** Update File:", "*** Add File:", "*** Delete File:", "*** Move to:"] {
            if let Some(rest) = s.strip_prefix(pfx) {
                let cand = rest.trim();
                if !cand.is_empty() { paths.push(cand.to_string()); }
                break;
            }
        }
    }
    paths
}

fn extract_target_paths(low_tool: &str, inp: &BTreeMap<String, JsonValue>, cwd: &Path, env: EnvFn<'_>) -> Vec<PathBuf> {
    let mut raws = Vec::new();
    if matches!(low_tool, "apply_patch" | "patch") {
        raws.extend(extract_apply_patch_paths(inp));
    }
    const SINGLE_KEYS: &[&str] = &[
        "path", "filepath", "targetfile", "absolutepath", "file", "notebookpath",
        "searchpath", "searchdirectory", "directorypath", "dirpath", "directory", "dir", "root", "folder",
    ];
    if let Some(single) = first_str(inp, SINGLE_KEYS) {
        raws.push(single);
    }
    for (k, v) in inp {
        if matches!(norm_key(k).as_str(), "paths" | "files" | "filepaths" | "includes" | "targets") {
            let parsed_arr = if let Some(s) = v.as_str() {
                let uv = unwrap_json_str(s);
                if uv.starts_with('[') { parse_json(&uv).ok() } else { None }
            } else {
                None
            };
            let seq = parsed_arr.as_ref().and_then(JsonValue::as_array).or_else(|| v.as_array());
            if let Some(items) = seq {
                for item in items {
                    if let Some(s) = item.as_str() && !s.trim().is_empty() {
                        raws.push(unwrap_json_str(s));
                    }
                }
            }
        }
    }
    if raws.is_empty() && SEARCH_LIST_TOOLS.contains(&low_tool) {
        raws.push(cwd.display().to_string());
    }
    raws.into_iter()
        .filter(|r| !expand_path_str(r, env).is_empty())
        .map(|r| norm_join(cwd, &r, env))
        .collect()
}

pub(crate) fn handle_file_or_search_tool(
    tool: &str,
    low_tool: &str,
    inp: &BTreeMap<String, JsonValue>,
    cwd: &Path,
    payload: &BTreeMap<String, JsonValue>,
    is_agy: bool,
    env: EnvFn<'_>,
) -> HookOutcome {
    let cwd_cfg = find_aice_config(cwd, env);
    let (cwd_root, cwd_enabled) = match &cwd_cfg {
        Some((r, en, _)) => (Some(r.as_path()), Some(*en)),
        None => (None, None),
    };
    if cwd_enabled == Some(false) {
        return HookOutcome {
            is_agy,
            decision: HookDecision::Allow,
            routing: Some(make_routing(cwd_root.unwrap_or(cwd), tool, cwd, "fallback", "disabled_project", is_agy)),
        };
    }
    let targets = extract_target_paths(low_tool, inp, cwd, env);
    if targets.is_empty() {
        return HookOutcome { is_agy, decision: HookDecision::Allow, routing: None };
    }
    let is_read = is_read_search_tool(low_tool);
    let mut governed = Vec::new();
    let (mut fb_reason, mut fb_root, mut fb_target) =
        (None::<&'static str>, cwd_root.map(Path::to_path_buf), targets[0].clone());
    for t in targets {
        if is_exempt_path(&t) {
            fb_reason = fb_reason.or(Some("exempt_aice_file"));
            continue;
        }
        if is_multimodal_or_binary(&t) {
            fb_reason = fb_reason.or(Some("multimodal_or_binary"));
            fb_target = t;
            continue;
        }
        let t_cfg = find_aice_config(&t, env);
        if let Some((tr, false, _)) = t_cfg {
            fb_reason = Some("disabled_project");
            fb_root = Some(tr);
            fb_target = t;
            continue;
        }
        if is_read && let Some(cr) = cwd_root && cwd_enabled == Some(true) && !inside_root(cr, &t) {
            let cross = t_cfg.as_ref().is_some_and(|c| c.1) && !is_expected_external_read(cr, &t, env);
            fb_reason = Some(if cross { "cross_repo_read" } else { "external_path" });
            fb_target = t;
            continue;
        }
        match t_cfg {
            Some((tr, true, tm)) if inside_root(&tr, &t) => governed.push((t, tr, tm)),
            _ => {
                fb_reason = fb_reason.or(Some("external_path"));
                fb_target = t;
            }
        }
    }
    if governed.is_empty() {
        let routing = fb_reason
            .filter(|r| fb_root.is_some() || *r == "disabled_project")
            .map(|r| make_routing(fb_root.as_deref().unwrap_or(cwd), tool, &fb_target, "fallback", r, is_agy));
        return HookOutcome { is_agy, decision: HookDecision::Allow, routing };
    }
    let mut first_fallback: Option<(PathBuf, PathBuf)> = None;
    for (gov_target, gov_root, gov_mode) in governed {
        if is_subagent_no_aice(payload, gov_mode, is_agy, env) {
            first_fallback.get_or_insert((gov_root, gov_target));
            continue;
        }
        return HookOutcome {
            is_agy,
            decision: HookDecision::Deny { mode: gov_mode, tool_label: tool.to_string() },
            routing: Some(make_routing(&gov_root, tool, &gov_target, "hook_blocked", "native_file_tool", is_agy)),
        };
    }
    let routing = first_fallback
        .map(|(r, t)| make_routing(&r, tool, &t, "fallback", "subagent_no_aice", is_agy));
    HookOutcome { is_agy, decision: HookDecision::Allow, routing }
}
