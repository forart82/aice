use std::path::{Path, PathBuf};

use aice_governance::path_guard::{is_blocked_system_path, starts_with_contained};
use aice_governance::{JsonValue, find_project_root, load_config_checked};
pub use aice_pipeline::build_tools_list_result;

fn obj(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn jstr(s: &str) -> JsonValue { JsonValue::String(s.to_string()) }

const SUPPORTED_MCP_VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
const LATEST_MCP_VERSION: &str = "2025-11-25";
const MCP_INIT_INSTRUCTIONS: &str = "Use aice_read (2-4 targets/call or parallel) and aice_splice (2-4 files/call via === file ===; minimal <<< === >>> hunks) for workspace I/O.";

pub fn build_initialize_result() -> JsonValue { build_initialize_result_for(None) }
pub fn build_initialize_result_for(params: Option<&JsonValue>) -> JsonValue {
    build_initialize_result_with_note(params, None)
}

pub fn build_initialize_result_with_note(params: Option<&JsonValue>, note: Option<&str>) -> JsonValue {
    build_initialize_result_with_note_and_idioms(params, note, None)
}

pub fn build_initialize_result_with_note_and_idioms(
    params: Option<&JsonValue>,
    note: Option<&str>,
    pinned_idioms_table: Option<&str>,
) -> JsonValue {
    let negotiated = match params
        .and_then(JsonValue::as_object)
        .and_then(|m| m.get("protocolVersion"))
        .and_then(JsonValue::as_str)
    {
        None => "2024-11-05",
        Some(v) if SUPPORTED_MCP_VERSIONS.contains(&v) => v,
        Some(_) => LATEST_MCP_VERSION,
    };
    let mut instructions = match note {
        Some(n) if !n.is_empty() => format!("{MCP_INIT_INSTRUCTIONS} {n}"),
        _ => MCP_INIT_INSTRUCTIONS.to_string(),
    };
    if let Some(table) = pinned_idioms_table
        && !table.trim().is_empty()
    {
        instructions.push('\n');
        instructions.push_str(table.trim_end());
    }
    obj(vec![
        ("protocolVersion", jstr(negotiated)),
        ("capabilities", obj(vec![("tools", obj(vec![]))])),
        ("serverInfo", obj(vec![("name", jstr("aice-mcp")), ("version", jstr(env!("CARGO_PKG_VERSION")))])),
        ("instructions", JsonValue::String(instructions)),
    ])
}

const BLOCKED_SYSTEM_ROOTS: &[&str] = &[
    "/etc", "/proc", "/sys", "/dev", "/boot", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/run", "/var/log",
];
const AICE_MARKERS: [&str; 3] = ["aice.config.json", ".aicerc", ".aice-build"];
const PROJECT_MARKERS: [&str; 6] = ["package.json", "composer.json", "Cargo.toml", "go.mod", "pyproject.toml", ".git"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceRootResolution {
    Adopted(PathBuf),
    LaunchDisabledWithOverride { launch_root: PathBuf, requested: String },
    ExplicitTargetDisabled { target_root: PathBuf },
    KeepLaunch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceRootsResolution {
    Adopted(Vec<PathBuf>),
    LaunchDisabledWithOverride { launch_root: PathBuf, requested: String },
    ExplicitTargetDisabled { target_root: PathBuf },
    KeepLaunch,
}

enum CandidateOutcome { Adopted(PathBuf), Disabled(PathBuf), Rejected }

fn collect_root_candidates(params: Option<&JsonValue>) -> Vec<&str> {
    let Some(map) = params.and_then(JsonValue::as_object) else { return Vec::new(); };
    let mut out = Vec::new();
    for key in ["rootUri", "rootPath"] {
        if let Some(s) = map.get(key).and_then(JsonValue::as_str) { out.push(s); }
    }
    for key in ["workspaceFolders", "roots"] {
        for item in map.get(key).and_then(JsonValue::as_array).into_iter().flatten() {
            if let Some(s) = item.as_str() {
                out.push(s);
            } else if let Some(o) = item.as_object()
                && let Some(s) = o.get("uri").and_then(JsonValue::as_str).or_else(|| o.get("path").and_then(JsonValue::as_str))
            {
                out.push(s);
            }
        }
    }
    out
}

pub fn resolve_workspace_root(params: Option<&JsonValue>, launch_cwd: &Path) -> Option<PathBuf> {
    match resolve_workspace_root_detailed(params, launch_cwd) {
        WorkspaceRootResolution::Adopted(p) => Some(p),
        _ => None,
    }
}

pub fn resolve_workspace_root_detailed(
    params: Option<&JsonValue>,
    launch_cwd: &Path,
) -> WorkspaceRootResolution {
    match resolve_workspace_roots_detailed(params, launch_cwd) {
        WorkspaceRootsResolution::Adopted(roots) => roots.into_iter().next().map_or(WorkspaceRootResolution::KeepLaunch, WorkspaceRootResolution::Adopted),
        WorkspaceRootsResolution::LaunchDisabledWithOverride { launch_root, requested } => WorkspaceRootResolution::LaunchDisabledWithOverride { launch_root, requested },
        WorkspaceRootsResolution::ExplicitTargetDisabled { target_root } => WorkspaceRootResolution::ExplicitTargetDisabled { target_root },
        WorkspaceRootsResolution::KeepLaunch => WorkspaceRootResolution::KeepLaunch,
    }
}

pub fn resolve_workspace_roots_detailed(
    params: Option<&JsonValue>,
    launch_cwd: &Path,
) -> WorkspaceRootsResolution {
    let candidates = collect_root_candidates(params);
    if candidates.is_empty() { return WorkspaceRootsResolution::KeepLaunch; }
    let launch_root = find_project_root(launch_cwd);
    let Ok(cfg) = load_config_checked(&launch_root) else { return WorkspaceRootsResolution::KeepLaunch; };
    let launch_root_canon = std::fs::canonicalize(&launch_root).ok();
    if !cfg.enabled {
        let diff = candidates.into_iter().find(|raw| {
            parse_candidate_path(raw, launch_cwd).is_some_and(|joined| {
                match (launch_root_canon.as_deref(), std::fs::canonicalize(&joined).ok().as_deref()) {
                    (Some(lr), Some(tr)) => !starts_with_contained(tr, lr),
                    _ => joined != launch_root,
                }
            })
        });
        return match diff {
            Some(req) => WorkspaceRootsResolution::LaunchDisabledWithOverride { launch_root, requested: req.trim().to_string() },
            None => WorkspaceRootsResolution::KeepLaunch,
        };
    }
    let Some(launch_root_canon) = launch_root_canon else { return WorkspaceRootsResolution::KeepLaunch; };
    let contained_root = active_project_root_canon(&launch_root, &launch_root_canon);
    let mut adopted = Vec::new();
    let mut first_disabled = None;
    for raw in candidates {
        match classify_root_candidate(raw, launch_cwd, contained_root.as_deref()) {
            CandidateOutcome::Adopted(p) if !adopted.contains(&p) => adopted.push(p),
            CandidateOutcome::Adopted(_) => {}
            CandidateOutcome::Disabled(t) if first_disabled.is_none() => first_disabled = Some(t),
            _ => {}
        }
    }
    if !adopted.is_empty() {
        return WorkspaceRootsResolution::Adopted(adopted);
    }
    first_disabled.map_or(WorkspaceRootsResolution::KeepLaunch, |target_root| {
        WorkspaceRootsResolution::ExplicitTargetDisabled { target_root }
    })
}

fn active_project_root_canon(launch_root: &Path, launch_root_canon: &Path) -> Option<PathBuf> {
    if launch_root_canon == Path::new("/") { return None; }
    if AICE_MARKERS.iter().any(|m| launch_root.join(m).exists()) {
        return Some(launch_root_canon.to_path_buf());
    }
    let home_canon = std::env::var_os("HOME").and_then(|h| std::fs::canonicalize(h).ok());
    let tmp_canon = std::fs::canonicalize(std::env::temp_dir()).ok();
    if home_canon.as_deref() == Some(launch_root_canon)
        || tmp_canon.as_deref() == Some(launch_root_canon)
        || matches!(launch_root_canon.to_str(), Some("/tmp" | "/var/tmp"))
    {
        return None;
    }
    PROJECT_MARKERS.iter().any(|m| launch_root.join(m).exists()).then(|| launch_root_canon.to_path_buf())
}

fn parse_candidate_path(raw: &str, launch_cwd: &Path) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') { return None; }
    let path_str = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("file://") {
        let rest = &trimmed[7..];
        let local = if rest.len() >= 9 && rest[..9].eq_ignore_ascii_case("localhost") { &rest[9..] } else { rest };
        let translated = translate_wsl_windows_path(&percent_decode(local)?);
        if !translated.starts_with('/') { return None; }
        translated
    } else {
        translate_wsl_windows_path(trimmed)
    };
    let raw_path = PathBuf::from(path_str);
    Some(if raw_path.is_absolute() { raw_path } else { launch_cwd.join(raw_path) })
}

fn classify_root_candidate(raw: &str, launch_cwd: &Path, contained_root: Option<&Path>) -> CandidateOutcome {
    let Some(joined) = parse_candidate_path(raw, launch_cwd) else { return CandidateOutcome::Rejected; };
    if is_blocked_system_root(&joined) { return CandidateOutcome::Rejected; };
    let Ok(canon) = std::fs::canonicalize(&joined) else { return CandidateOutcome::Rejected; };
    if !canon.is_dir() || is_blocked_system_root(&canon) { return CandidateOutcome::Rejected; }
    let target_root = find_project_root(&canon);
    if contained_root.is_some_and(|root| !starts_with_contained(&canon, root)) {
        return CandidateOutcome::Rejected;
    }
    match load_config_checked(&target_root) {
        Ok(cfg) if cfg.enabled => CandidateOutcome::Adopted(canon),
        Ok(_) => CandidateOutcome::Disabled(target_root),
        Err(_) => CandidateOutcome::Rejected,
    }
}

pub fn translate_wsl_windows_path(raw: &str) -> String {
    let slash = raw.replace('\\', "/");
    for unc in ["//wsl$/", "//wsl.localhost/", "wsl$/", "wsl.localhost/"] {
        if slash.len() > unc.len() && slash[..unc.len()].eq_ignore_ascii_case(unc) {
            let after_host = &slash[unc.len()..];
            if let Some(idx) = after_host.find('/') {
                return after_host[idx..].to_string();
            }
            return "/".to_string();
        }
    }
    let s = slash.strip_prefix('/').filter(|r| {
        let b = r.as_bytes();
        b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/')
    }).unwrap_or(&slash);
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/') {
        let drive = (b[0] as char).to_ascii_lowercase();
        let mount = format!("/mnt/{drive}");
        if Path::new(&mount).is_dir() {
            let tail = if b.len() == 2 { "/" } else { &s[2..] };
            return format!("{mount}{tail}");
        }
    }
    raw.to_string()
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            let byte = (hi << 4) | lo;
            if byte == 0 {
                return None;
            }
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn is_blocked_system_root(canon: &Path) -> bool {
    if canon == Path::new("/") || is_blocked_system_path(canon) {
        return true;
    }
    let lowered = canon.to_string_lossy().to_ascii_lowercase();
    let trimmed = lowered.trim_end_matches('/');
    let b = trimmed.as_bytes();
    if trimmed == "/mnt"
        || trimmed == "/mnt/wsl"
        || (b.len() == 6 && &b[..5] == b"/mnt/" && b[5].is_ascii_alphabetic())
        || (b.len() >= 14
            && &b[..5] == b"/mnt/"
            && b[5].is_ascii_alphabetic()
            && &b[6..14] == b"/windows"
            && (b.len() == 14 || b[14] == b'/'))
    {
        return true;
    }
    let lower_path = Path::new(trimmed);
    BLOCKED_SYSTEM_ROOTS
        .iter()
        .any(|prefix| canon.starts_with(prefix) || lower_path.starts_with(prefix))
}
