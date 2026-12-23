use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::config_discovery::{AiceSurfaceMode, strip_jsonc_comments};
use crate::hook_rt_paths::{EnvFn, env_home_dir, inside_root, realpath_best_effort};
use crate::json::{JsonValue, parse_json};

pub(crate) const FILE_TOOLS: &[&str] = &[
    "read_file", "view_file", "view_file_outline", "view_code_item",
    "read_many_files", "edit_file", "write_file", "write_to_file", "replace",
    "replace_file_content", "multi_replace_file_content", "sed_file",
    "read", "edit", "write", "multiedit", "notebookedit", "apply_patch", "patch",
];

pub(crate) const SEARCH_LIST_TOOLS: &[&str] = &[
    "grep_search", "find_by_name", "list_dir", "list_directory",
    "search_file_content", "grep", "glob", "ls",
];

pub(crate) const READ_ONLY_FILE_TOOLS: &[&str] = &[
    "read_file", "view_file", "view_file_outline", "view_code_item", "read_many_files", "read",
];

pub(crate) const SHELL_TOOLS: &[&str] = &[
    "bash", "run_command", "run_shell_command", "shell", "execute_command", "terminal",
];

const MULTIMODAL_BINARY_EXTS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".tiff", ".tif",
    ".avif", ".heic", ".heif", ".pdf", ".mp3", ".wav", ".ogg", ".flac", ".m4a",
    ".aac", ".opus", ".mp4", ".mov", ".avi", ".mkv", ".webm", ".zip", ".gz",
    ".tar", ".7z", ".rar", ".xz", ".zst", ".wasm", ".sqlite", ".sqlite3", ".db",
    ".bin", ".exe", ".dll", ".so", ".dylib", ".class", ".pyc", ".woff", ".woff2",
    ".ttf", ".otf", ".lockb",
];

pub(crate) const READONLY_SUBAGENT_ROLES: &[&str] = &[
    "teamwork_interviewer", "interviewer", "fast-scout", "scout-repo",
    "qa", "research", "researcher", "explorer_readonly",
];

pub(crate) const BLOCKED_SHELL_CMDS: &[&str] = &[
    "cat", "head", "tail", "nl", "sed", "awk", "grep", "rg", "find", "tee",
];

pub(crate) const WRAPPER_CMDS: &[&str] = &["env", "command", "time", "nice", "nohup"];
pub(crate) const SUBSHELL_CMDS: &[&str] = &["sh", "bash", "zsh", "dash"];

const BUILD_CACHE_DIRS: &[&str] = &[
    "target", "build", "dist", "node_modules", "__pycache__", ".pytest_cache",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PathClass {
    Exempt,
    Binary,
    Disabled(Option<PathBuf>),
    CrossRepo(Option<PathBuf>),
    External,
    Governed(PathBuf, AiceSurfaceMode),
}

pub(crate) fn is_read_search_tool(low_tool: &str) -> bool {
    READ_ONLY_FILE_TOOLS.contains(&low_tool) || SEARCH_LIST_TOOLS.contains(&low_tool)
}

fn is_stop_boundary(dir: &Path, start_dir: &Path, env: EnvFn<'_>) -> bool {
    if dir == start_dir {
        return false;
    }
    let norm = realpath_best_effort(dir);
    let home = realpath_best_effort(&env_home_dir(env));
    let s = norm.to_string_lossy();
    if matches!(s.as_ref(), "/" | "/home" | "/Users" | "/tmp" | "/var/tmp" | "/mnt" | "/mnt/wsl")
        || norm == home
    {
        return true;
    }
    let b = s.as_bytes();
    b.len() == 6 && &b[..5] == b"/mnt/" && b[5].is_ascii_alphabetic()
}

fn parse_cfg_obj(obj: &BTreeMap<String, JsonValue>) -> (bool, AiceSurfaceMode) {
    let enabled = obj.get("enabled").and_then(JsonValue::as_bool) != Some(false);
    let mode = obj
        .get("mode")
        .and_then(JsonValue::as_str)
        .and_then(AiceSurfaceMode::parse)
        .unwrap_or(AiceSurfaceMode::Cli);
    (enabled, mode)
}

pub(crate) fn find_aice_config(start_path: &Path, env: EnvFn<'_>) -> Option<(PathBuf, bool, AiceSurfaceMode)> {
    let mut cur = realpath_best_effort(start_path);
    if !cur.is_dir()
        && let Some(p) = cur.parent()
    {
        cur = p.to_path_buf();
    }
    let start_dir = cur.clone();
    let mut project_fallback: Option<PathBuf> = None;
    loop {
        if is_stop_boundary(&cur, &start_dir, env) {
            break;
        }
        for name in ["aice.config.json", ".aicerc"] {
            let cfg_p = cur.join(name);
            if cfg_p.is_file() {
                let raw = std::fs::read_to_string(&cfg_p).ok()?;
                let cleaned = strip_jsonc_comments(raw.trim_start_matches('\u{feff}'));
                let val = parse_json(&cleaned).ok()?;
                let obj = val.as_object()?;
                let (en, mode) = parse_cfg_obj(obj);
                return Some((realpath_best_effort(&cur), en, mode));
            }
        }
        if project_fallback.is_none() && !is_stop_boundary(&cur, Path::new(""), env) && has_project_marker(&cur) {
            project_fallback = Some(realpath_best_effort(&cur));
        }
        let pkg_p = cur.join("package.json");
        if pkg_p.is_file() {
            let Ok(raw) = std::fs::read_to_string(&pkg_p) else { return None; };
            let Ok(val) = parse_json(raw.trim_start_matches('\u{feff}')) else { return None; };
            if let Some(acfg) = val.as_object().and_then(|o| o.get("aice")).and_then(JsonValue::as_object) {
                let (en, mode) = parse_cfg_obj(acfg);
                return Some((realpath_best_effort(&cur), en, mode));
            }
        }
        let Some(parent) = cur.parent().map(Path::to_path_buf) else { break; };
        if parent == cur {
            break;
        }
        cur = parent;
    }
    // Zero-config global default: a real project root without aice.config.json is governed (enabled).
    project_fallback.map(|root| (root, true, AiceSurfaceMode::Both))
}

fn has_project_marker(dir: &Path) -> bool {
    [".git", "Cargo.toml", "package.json", "go.mod", "pyproject.toml", "composer.json"]
        .iter()
        .any(|m| dir.join(m).exists())
}

pub(crate) fn is_exempt_path(path: &Path) -> bool {
    let s = path.to_string_lossy().replace('\\', "/");
    let base = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if matches!(base, "aice.config.json" | ".aicerc" | "instructions.md") {
        return true;
    }
    s.contains("/mcp/") && s.ends_with(".json")
}

pub(crate) fn is_multimodal_or_binary(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else { return false; };
    let dot_ext = format!(".{}", ext.to_ascii_lowercase());
    MULTIMODAL_BINARY_EXTS.contains(&dot_ext.as_str())
}

pub(crate) fn is_exempt_build_or_temp_write(t_root: &Path, abs_path: &Path, env: EnvFn<'_>) -> bool {
    let real = realpath_best_effort(abs_path);
    let Ok(rel) = real.strip_prefix(t_root) else { return false; };
    for comp in rel.components() {
        if let Component::Normal(seg) = comp
            && let Some(name) = seg.to_str()
            && BUILD_CACHE_DIRS.contains(&name)
        {
            return true;
        }
    }
    if let Some(name) = rel.file_name().and_then(|n| n.to_str()) {
        let low = name.to_ascii_lowercase();
        if low.ends_with(".tmp") || low.ends_with(".o") {
            return true;
        }
    }
    if let Some(td) = env("TMPDIR") {
        let td_real = realpath_best_effort(Path::new(td.trim()));
        if td_real != t_root && !t_root.starts_with(&td_real) && real.starts_with(&td_real) {
            return true;
        }
    }
    false
}

pub(crate) fn is_expected_external_read(cwd_root: &Path, target: &Path, env: EnvFn<'_>) -> bool {
    let t_real = realpath_best_effort(target);
    let home = realpath_best_effort(&env_home_dir(env));
    let gemini = home.join(".gemini");
    let gemini_wt = gemini.join("antigravity-cli").join("worktrees");
    if (t_real.starts_with(&gemini) && !t_real.starts_with(&gemini_wt))
        || t_real.starts_with(home.join(".claude"))
        || t_real.starts_with(home.join(".codex"))
        || t_real.file_name().and_then(|n| n.to_str()) == Some("SKILL.md")
    {
        return true;
    }
    git_worktree_parent_root(cwd_root).is_some_and(|parent| inside_root(&parent, &t_real))
}

fn git_worktree_parent_root(worktree_root: &Path) -> Option<PathBuf> {
    let dot_git = worktree_root.join(".git");
    let meta = std::fs::metadata(&dot_git).ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let raw = std::fs::read_to_string(&dot_git).ok()?;
    let line = raw.lines().next()?.trim();
    let gitdir_raw = line.strip_prefix("gitdir:")?.trim();
    if gitdir_raw.is_empty() {
        return None;
    }
    let p = Path::new(gitdir_raw);
    let abs = if p.is_absolute() { p.to_path_buf() } else { worktree_root.join(p) };
    let norm = realpath_best_effort(&abs);
    let wt_dir = norm.parent()?;
    if wt_dir.file_name().and_then(|n| n.to_str()) != Some("worktrees") {
        return None;
    }
    let git_parent = wt_dir.parent()?;
    if git_parent.file_name().and_then(|n| n.to_str()) != Some(".git") {
        return None;
    }
    git_parent.parent().map(Path::to_path_buf)
}

pub(crate) fn classify_path(
    abs_p: &Path,
    cwd_root: Option<&Path>,
    cwd_enabled: Option<bool>,
    is_read: bool,
    env: EnvFn<'_>,
) -> PathClass {
    if is_exempt_path(abs_p) {
        return PathClass::Exempt;
    }
    if is_read && is_multimodal_or_binary(abs_p) {
        return PathClass::Binary;
    }
    let found = find_aice_config(abs_p, env);
    if let Some((ref t_root, false, _)) = found {
        return PathClass::Disabled(Some(t_root.clone()));
    }
    if is_read && let Some(cr) = cwd_root && cwd_enabled == Some(true) && !inside_root(cr, abs_p) {
        if is_expected_external_read(cr, abs_p, env) {
            return PathClass::External;
        }
        return match found {
            Some((t_root, true, _)) => PathClass::CrossRepo(Some(t_root)),
            _ => PathClass::External,
        };
    }
    match found {
        Some((t_root, true, t_mode)) if inside_root(&t_root, abs_p) => {
            if !is_read && is_exempt_build_or_temp_write(&t_root, abs_p, env) {
                PathClass::Exempt
            } else {
                PathClass::Governed(t_root, t_mode)
            }
        }
        _ => PathClass::External,
    }
}
