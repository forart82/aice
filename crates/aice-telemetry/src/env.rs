use std::path::{Path, PathBuf};

use aice_governance::{find_project_root, resolve_aice_home};

pub fn std_env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

pub fn resolve_gains_path_with(
    explicit: Option<&Path>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> PathBuf {
    if let Some(p) = explicit {
        if p.is_dir() || (p.extension().is_none() && p.to_string_lossy().ends_with('/')) {
            return p.join("gains.jsonl");
        }
        return p.to_path_buf();
    }
    if let Some(p) = env_fn("AICE_TELEMETRY_PATH") {
        return PathBuf::from(p);
    }
    if let Some(dir) = env_fn("AICE_TELEMETRY_DIR") {
        return PathBuf::from(dir).join("gains.jsonl");
    }
    if let Some(home) = env_fn("AICE_HOME") {
        return PathBuf::from(home).join("telemetry").join("gains.jsonl");
    }
    if let Some(home) = env_fn("HOME") {
        return PathBuf::from(home).join(".aice").join("telemetry").join("gains.jsonl");
    }
    resolve_aice_home().join("telemetry").join("gains.jsonl")
}

pub(crate) fn resolve_errors_path_with(
    explicit: Option<&Path>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> PathBuf {
    if let Some(p) = env_fn("AICE_TELEMETRY_ERRORS_PATH") {
        return PathBuf::from(p);
    }
    let gains = resolve_gains_path_with(explicit, env_fn);
    gains
        .parent()
        .map(|d| d.join("errors.jsonl"))
        .unwrap_or_else(|| PathBuf::from("errors.jsonl"))
}

pub(crate) fn resolve_routing_path_with(
    explicit: Option<&Path>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> PathBuf {
    if let Some(p) = env_fn("AICE_ROUTING_TELEMETRY_PATH") {
        return PathBuf::from(p);
    }
    let gains = resolve_gains_path_with(explicit, env_fn);
    gains
        .parent()
        .map(|d| d.join("routing.jsonl"))
        .unwrap_or_else(|| PathBuf::from("routing.jsonl"))
}

pub fn has_telemetry_override_with(
    explicit: Option<&Path>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> bool {
    explicit.is_some()
        || env_fn("AICE_TELEMETRY_PATH").is_some()
        || env_fn("AICE_TELEMETRY_DIR").is_some()
        || env_fn("AICE_HOME").is_some()
        || env_fn("AICE_ROUTING_TELEMETRY_PATH").is_some()
}

pub fn is_ephemeral_path(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/");
    let trim = norm.trim_end_matches('/');
    let sys_tmp = std::env::temp_dir().to_string_lossy().replace('\\', "/");
    let sys_tmp_trim = sys_tmp.trim_end_matches('/');
    if trim == "/tmp"
        || trim.starts_with("/tmp/")
        || trim == "/private/tmp"
        || trim.starts_with("/private/tmp/")
        || trim == "/var/tmp"
        || trim.starts_with("/var/tmp/")
        || trim == "/private/var/tmp"
        || trim.starts_with("/private/var/tmp/")
        || (!sys_tmp_trim.is_empty()
            && (trim == sys_tmp_trim || trim.starts_with(&format!("{sys_tmp_trim}/"))))
    {
        return true;
    }
    if trim.contains("/.worktrees/")
        || trim.ends_with("/.worktrees")
        || trim.contains("/.claude/worktrees/")
        || trim.ends_with("/.claude/worktrees")
        || trim.contains("/worktrees/")
        || trim.ends_with("/worktrees")
        || trim.contains("/scratch/teamwork")
    {
        return true;
    }
    let base = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let lower = trim.to_ascii_lowercase();
    base.starts_with("swarm-")
        || trim.contains("/swarm-")
        || base.starts_with("aice_bench_")
        || trim.contains("/aice_bench_")
        || base.starts_with("aice_golden_")
        || trim.contains("/aice_golden_")
        || lower.contains("stress-arena")
        || lower.contains("stress_arena")
        || has_holdout_bench_token(&lower)
}

fn has_holdout_bench_token(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    for i in 0..bytes.len().saturating_sub(3) {
        if bytes[i] == b'h'
            && bytes[i + 1] == b'o'
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
        {
            let prev_sep = i == 0 || matches!(bytes[i - 1], b'/' | b'_' | b'-');
            let next_sep = i + 4 == bytes.len() || matches!(bytes[i + 4], b'/' | b'_' | b'-');
            let num = (bytes[i + 2] - b'0') * 10 + (bytes[i + 3] - b'0');
            if prev_sep && next_sep && (1..=34).contains(&num) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn is_ephemeral_workspace_with(
    cwd: Option<&Path>,
    project_root: Option<&Path>,
    target_path: Option<&Path>,
    explicit_telemetry: Option<&Path>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> bool {
    if has_telemetry_override_with(explicit_telemetry, env_fn) {
        return false;
    }
    [cwd, project_root, target_path]
        .into_iter()
        .flatten()
        .any(is_ephemeral_path)
}

const ANTIGRAVITY_KEYS: &[&str] = &[
    "ANTIGRAVITY_CLI", "ANTIGRAVITY_AGENT", "ANTIGRAVITY_AGENT_NAME",
    "ANTIGRAVITY_CONVERSATION_ID", "ANTIGRAVITY_APP_DATA_DIR", "ANTIGRAVITY_SESSION",
    "AGY_SESSION", "AGY_CLI", "AGY_CONVERSATION_ID", "AGY_MODEL",
];
const CLAUDE_KEYS: &[&str] = &[
    "CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_PROJECT_DIR",
    "CLAUDE_AGENT_NAME", "CLAUDE_SESSION_ID", "CLAUDE_CODE", "CLAUDE_CONFIG_DIR",
];
const CODEX_KEYS: &[&str] = &[
    "CODEX_SANDBOX", "CODEX_CLI", "CODEX_THREAD_ID", "CODEX_HOME", "OPENAI_CODEX",
];

pub fn detect_caller_agent_with(surface: &str, env_fn: &dyn Fn(&str) -> Option<String>) -> String {
    if let Some(a) = env_fn("AICE_AGENT") {
        return a;
    }
    if ANTIGRAVITY_KEYS.iter().any(|k| env_fn(k).is_some()) {
        return "antigravity".to_string();
    }
    if env_fn("GEMINI_CLI").is_some() {
        return "gemini-cli".to_string();
    }
    if CLAUDE_KEYS.iter().any(|k| env_fn(k).is_some()) {
        return "claude-code".to_string();
    }
    if CODEX_KEYS.iter().any(|k| env_fn(k).is_some()) {
        return "codex".to_string();
    }
    if env_fn("OPENCODE").is_some() || env_fn("OPENCODE_CLI").is_some() || env_fn("OPENCODE_SESSION").is_some() {
        return "opencode".to_string();
    }
    if env_fn("AIDER").is_some() || env_fn("AIDER_MODEL").is_some() || env_fn("AIDER_DARK_MODE").is_some() {
        return "aider".to_string();
    }
    if env_fn("GOOSE_PROVIDER").is_some() || env_fn("GOOSE_MODE").is_some() || env_fn("GOOSE_SESSION").is_some() {
        return "goose".to_string();
    }
    if env_fn("CURSOR_TRACE_ID").is_some() || env_fn("CURSOR_SESSION").is_some() || env_fn("CURSOR_CLI").is_some() {
        return "cursor".to_string();
    }
    if surface == "mcp" { "mcp".to_string() } else { "cli".to_string() }
}

pub fn detect_caller_agent(surface: &str) -> String {
    if let Some(a) = std_env("AICE_AGENT") {
        return a;
    }
    let vars: Vec<(String, String)> = std::env::vars()
        .filter(|(_, v)| !v.trim().is_empty())
        .collect();
    let has_prefix = |prefixes: &[&str]| -> bool {
        vars.iter()
            .any(|(k, _)| prefixes.iter().any(|p| k.starts_with(p)))
    };
    if has_prefix(&["ANTIGRAVITY_", "AGY_"]) {
        return "antigravity".to_string();
    }
    if has_prefix(&["GEMINI_CLI"]) {
        return "gemini-cli".to_string();
    }
    if vars.iter().any(|(k, _)| k == "CLAUDECODE") || has_prefix(&["CLAUDE_"]) {
        return "claude-code".to_string();
    }
    if has_prefix(&["CODEX_"]) || vars.iter().any(|(k, _)| k == "OPENAI_CODEX") {
        return "codex".to_string();
    }
    if vars.iter().any(|(k, _)| k == "OPENCODE") || has_prefix(&["OPENCODE_"]) {
        return "opencode".to_string();
    }
    if vars.iter().any(|(k, _)| k == "AIDER") || has_prefix(&["AIDER_"]) {
        return "aider".to_string();
    }
    if has_prefix(&["GOOSE_"]) {
        return "goose".to_string();
    }
    if has_prefix(&["CURSOR_"]) {
        return "cursor".to_string();
    }
    if surface == "mcp" { "mcp".to_string() } else { "cli".to_string() }
}

pub(crate) fn is_explicit_project_path_query(filter: &str) -> bool {
    let t = filter.trim();
    t == "."
        || t == ".."
        || t.starts_with('/')
        || t.starts_with("./")
        || t.starts_with("../")
        || t.contains('/')
        || t.contains('\\')
}

pub(crate) fn normalize_lexical_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

pub(crate) fn canonicalize_or_normalize(path: &Path) -> PathBuf {
    if path.exists()
        && let Ok(canon) = std::fs::canonicalize(path)
    {
        return canon;
    }
    normalize_lexical_path(path)
}

pub fn resolve_project_filter_target(filter: Option<&str>, cwd: &Path) -> PathBuf {
    let base_cwd = canonicalize_or_normalize(cwd);
    let Some(raw) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return canonicalize_or_normalize(&find_project_root(&base_cwd));
    };
    if raw == "." {
        return canonicalize_or_normalize(&find_project_root(&base_cwd));
    }
    let cand = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        cwd.join(raw)
    };
    let resolved = canonicalize_or_normalize(&cand);
    if resolved.exists() {
        let root = find_project_root(&resolved);
        return canonicalize_or_normalize(&root);
    }
    resolved
}
