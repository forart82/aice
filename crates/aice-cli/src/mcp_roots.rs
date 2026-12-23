use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aice_governance::heredoc_targets::has_non_drive_colon_slash_str;
use aice_governance::path_guard::starts_with_contained;
use aice_governance::{
    JsonValue, find_project_root, load_config, load_config_checked, parse_json,
    split_target_selector_in_dir,
};
use aice_pipeline::{SeenIdiomsMap, StdoutWriter};
use aice_telemetry::{RecordTelemetryErrorInput, record_error_event};

use crate::cmd_write_quotes::unquote_target_spec;
use crate::mcp_args::split_read_target_string;
use crate::mcp_schemas::{
    WorkspaceRootsResolution, is_blocked_system_root, resolve_workspace_roots_detailed,
};

pub(crate) struct McpSessionState {
    pub launch_cwd: PathBuf,
    pub session_roots: Vec<PathBuf>,
    pub disabled_default_root: Option<PathBuf>,
    pub initialized: bool,
    pub client_supports_roots: bool,
    pub pending_roots_req_id: Option<i64>,
    pub next_server_req_id: i64,
    pub seen_idioms: SeenIdiomsMap,
}

impl McpSessionState {
    pub(crate) fn new(cwd: &Path) -> Self {
        Self {
            launch_cwd: cwd.to_path_buf(),
            session_roots: Vec::new(),
            disabled_default_root: None,
            initialized: false,
            client_supports_roots: false,
            pending_roots_req_id: None,
            next_server_req_id: 900_001,
            seen_idioms: SeenIdiomsMap::new(),
        }
    }

    pub(crate) fn default_cwd(&self) -> &Path {
        self.session_roots
            .first()
            .map(PathBuf::as_path)
            .or(self.disabled_default_root.as_deref())
            .unwrap_or(&self.launch_cwd)
    }
}

pub(crate) fn record_mcp_error(cwd: &Path, operation: &str, file_path: &str, msg: &str) {
    let root = find_project_root(cwd);
    if !load_config(&root).enabled {
        return;
    }
    record_error_event(&RecordTelemetryErrorInput {
        target_path: None,
        project_root: Some(&root),
        file_path: Some(file_path),
        operation,
        surface: "mcp",
        agent: None,
        error_message: msg,
        wasted_input_tokens: None,
        explicit_telemetry_path: None,
    });
}

pub(crate) fn send_roots_list_request(state: &mut McpSessionState, framed: bool) {
    let req_id = state.next_server_req_id;
    state.next_server_req_id += 1;
    state.pending_roots_req_id = Some(req_id);
    let payload = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"method\":\"roots/list\",\"params\":{{}}}}"
    );
    StdoutWriter::emit_mcp_frame(&payload, framed);
}

pub(crate) fn apply_roots_list_result(state: &mut McpSessionState, result_val: &JsonValue) {
    let explicit_empty = result_val
        .as_object()
        .and_then(|o| o.get("roots"))
        .and_then(JsonValue::as_array)
        .is_some_and(|a| a.is_empty());
    match resolve_workspace_roots_detailed(Some(result_val), &state.launch_cwd) {
        WorkspaceRootsResolution::Adopted(roots) => {
            state.session_roots = roots;
            state.disabled_default_root = None;
        }
        WorkspaceRootsResolution::ExplicitTargetDisabled { target_root } => {
            state.session_roots.clear();
            state.disabled_default_root = Some(target_root);
        }
        WorkspaceRootsResolution::LaunchDisabledWithOverride { .. }
        | WorkspaceRootsResolution::KeepLaunch => {
            if explicit_empty {
                state.session_roots.clear();
            }
        }
    }
}

fn has_explicit_aice_marker(dir: &Path) -> bool {
    if ["aice.config.json", ".aicerc", ".aice-build"]
        .iter()
        .any(|m| dir.join(m).exists())
    {
        return true;
    }
    let pkg = dir.join("package.json");
    pkg.is_file()
        && std::fs::read_to_string(&pkg)
            .ok()
            .and_then(|s| parse_json(&s).ok())
            .is_some_and(|v| {
                v.as_object()
                    .and_then(|m| m.get("aice"))
                    .and_then(JsonValue::as_object)
                    .is_some()
            })
}

fn has_project_marker(dir: &Path) -> bool {
    has_explicit_aice_marker(dir)
        || [".git", "Cargo.toml", "package.json", "go.mod", "pyproject.toml", "composer.json"]
            .iter()
            .any(|m| dir.join(m).exists())
}

fn canonical_existing_ancestor(p: &Path) -> Option<PathBuf> {
    let mut cur = p.to_path_buf();
    loop {
        if cur.exists() {
            return std::fs::canonicalize(&cur).ok();
        }
        if !cur.pop() {
            return None;
        }
    }
}

fn is_path_blocked(p: &Path) -> bool {
    is_blocked_system_root(p) || canonical_existing_ancestor(p).is_some_and(|c| is_blocked_system_root(&c))
}

fn push_if_nonempty(out: &mut Vec<String>, s: &str) {
    let t = s.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
}

fn collect_read_hints(args: &BTreeMap<String, JsonValue>, launch_cwd: &Path, out: &mut Vec<String>) {
    for k in ["path", "filePath", "fileOrDir", "file", "dir", "target", "inputPath", "source"] {
        if let Some(JsonValue::String(s)) = args.get(k) {
            out.extend(split_read_target_string(s, launch_cwd));
        }
    }
    for k in ["targets", "paths", "files", "filesOrDirs", "ranges"] {
        match args.get(k) {
            Some(JsonValue::Array(arr)) => {
                for item in arr {
                    match item {
                        JsonValue::String(s) => push_if_nonempty(out, s),
                        JsonValue::Object(o) => {
                            for pk in ["path", "filePath", "target", "file"] {
                                if let Some(JsonValue::String(s)) = o.get(pk) {
                                    push_if_nonempty(out, s);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some(JsonValue::String(s)) => out.extend(split_read_target_string(s, launch_cwd)),
            _ => {}
        }
    }
}

fn collect_write_hints(args: &BTreeMap<String, JsonValue>, out: &mut Vec<String>) {
    for k in ["filePath", "path", "file", "fileOrDir", "target"] {
        if let Some(JsonValue::String(s)) = args.get(k) {
            push_if_nonempty(out, s);
        }
    }
    for k in ["edits", "files", "batch"] {
        match args.get(k) {
            Some(JsonValue::Array(arr)) => {
                for item in arr {
                    if let Some(o) = item.as_object() {
                        for pk in ["filePath", "file", "path", "file_path", "target"] {
                            if let Some(JsonValue::String(s)) = o.get(pk) {
                                push_if_nonempty(out, s);
                            }
                        }
                    }
                }
            }
            Some(JsonValue::String(s)) if s.contains("===") => {
                for line in s.lines() {
                    let t = line.trim();
                    if t.starts_with("===") && t.len() > 6 && !t.bytes().all(|b| b == b'=') {
                        let inner = t.trim_matches('=').trim();
                        if !inner.is_empty() && !inner.starts_with([':', '#']) {
                            push_if_nonempty(out, &unquote_target_spec(inner));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(JsonValue::String(code)) = args.get("code").or_else(|| args.get("patch"))
        && code.contains("===")
    {
        for line in code.lines() {
            let t = line.trim();
            if t.starts_with("===") && t.len() > 6 && !t.bytes().all(|b| b == b'=') {
                let inner = t.trim_matches('=').trim();
                if !inner.is_empty() && !inner.starts_with([':', '#']) {
                    push_if_nonempty(out, &unquote_target_spec(inner));
                }
            }
        }
    }
}

fn target_base_path(raw: &str, cwd_hint: &Path) -> String {
    let unq = unquote_target_spec(raw);
    split_target_selector_in_dir(&unq, cwd_hint).0.to_string()
}

pub(crate) fn resolve_call_cwd(
    tool_name: &str,
    args: &BTreeMap<String, JsonValue>,
    launch_cwd: &Path,
    session_roots: &[PathBuf],
    disabled_default_root: Option<&Path>,
) -> Result<PathBuf, String> {
    let fallback_cwd = session_roots
        .first()
        .map(PathBuf::as_path)
        .or(disabled_default_root)
        .unwrap_or(launch_cwd);

    let mut hints = Vec::new();
    if tool_name == "aice_read" {
        collect_read_hints(args, fallback_cwd, &mut hints);
    } else if tool_name == "aice_splice" {
        collect_write_hints(args, &mut hints);
    }

    let mut abs_targets = Vec::new();
    for raw in &hints {
        let base = target_base_path(raw, fallback_cwd);
        let p = Path::new(&base);
        if p.is_absolute() && !has_non_drive_colon_slash_str(&base) {
            if is_path_blocked(p) {
                return Err(format!("Blocked system or neutral root: {}", p.display()));
            }
            abs_targets.push(p.to_path_buf());
        }
    }

    if let Some(first_abs) = abs_targets.first() {
        let canon_target = canonical_existing_ancestor(first_abs).unwrap_or_else(|| first_abs.clone());
        for root in session_roots {
            if starts_with_contained(&canon_target, root) || starts_with_contained(first_abs, root) {
                return Ok(root.clone());
            }
        }
        let proj_root = find_project_root(&canon_target);
        if !is_path_blocked(&proj_root)
            && has_project_marker(&proj_root)
            && load_config_checked(&proj_root).is_ok_and(|c| c.enabled)
        {
            return Ok(proj_root);
        }
        return Ok(fallback_cwd.to_path_buf());
    }

    if session_roots.len() > 1 {
        for raw in &hints {
            for root in session_roots {
                let unq = unquote_target_spec(raw);
                let base = split_target_selector_in_dir(&unq, root).0;
                if !base.is_empty() && base != "." && root.join(base).exists() {
                    return Ok(root.clone());
                }
            }
        }
    }

    Ok(fallback_cwd.to_path_buf())
}
