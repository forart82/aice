use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aice_governance::path_guard::{is_blocked_system_path, starts_with_contained};
use aice_governance::{JsonValue, find_project_root, load_config_checked};
pub use aice_pipeline::build_tools_list_result;

fn obj(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    let mut map = BTreeMap::new();
    for (k, v) in entries {
        map.insert(k.to_string(), v);
    }
    JsonValue::Object(map)
}

fn jstr(s: &str) -> JsonValue {
    JsonValue::String(s.to_string())
}

const SUPPORTED_MCP_VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
const LATEST_MCP_VERSION: &str = "2025-11-25";

const MCP_INIT_INSTRUCTIONS: &str = "Use aice_read (read/search/find) and aice_splice (symbol/line/hunk/batch edits) for all workspace file reads and writes unless aice.config.json sets enabled:false. Prefer 1-turn batched/parallel aice_read calls with selectors (file:sym, file:L1-L50) over sequential paging; batch multi-file edits in one aice_splice call using === file:sym === or <<< === >>> hunks.";

pub fn build_initialize_result() -> JsonValue {
    build_initialize_result_for(None)
}

pub fn build_initialize_result_for(params: Option<&JsonValue>) -> JsonValue {
    let requested = params
        .and_then(JsonValue::as_object)
        .and_then(|m| m.get("protocolVersion"))
        .and_then(JsonValue::as_str);
    let negotiated = match requested {
        None => "2024-11-05",
        Some(v) if SUPPORTED_MCP_VERSIONS.contains(&v) => v,
        Some(_) => LATEST_MCP_VERSION,
    };
    obj(vec![
        ("protocolVersion", jstr(negotiated)),
        ("capabilities", obj(vec![("tools", obj(vec![]))])),
        (
            "serverInfo",
            obj(vec![
                ("name", jstr("aice-mcp")),
                ("version", jstr(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
        ("instructions", jstr(MCP_INIT_INSTRUCTIONS)),
    ])
}

const BLOCKED_SYSTEM_ROOTS: &[&str] = &[
    "/etc", "/proc", "/sys", "/dev", "/boot", "/usr", "/bin", "/sbin", "/lib", "/lib64",
    "/run", "/var/log",
];

const AICE_MARKERS: [&str; 3] = [
    "aice.config.json",
    ".aicerc",
    ".aice-build",
];

const PROJECT_MARKERS: [&str; 6] = [
    "package.json",
    "composer.json",
    "Cargo.toml",
    "go.mod",
    "pyproject.toml",
    ".git",
];

pub fn resolve_workspace_root(
    params: Option<&JsonValue>,
    launch_cwd: &Path,
) -> Option<PathBuf> {
    let launch_root = find_project_root(launch_cwd);
    let Ok(cfg) = load_config_checked(&launch_root) else {
        return None;
    };
    if !cfg.enabled {
        return None;
    }
    let launch_root_canon = std::fs::canonicalize(&launch_root).ok()?;
    let contained_root = active_project_root_canon(&launch_root, &launch_root_canon);

    let map = params.and_then(JsonValue::as_object)?;
    let mut candidates = Vec::new();
    if let Some(s) = map.get("rootUri").and_then(JsonValue::as_str) {
        candidates.push(s);
    }
    if let Some(s) = map.get("rootPath").and_then(JsonValue::as_str) {
        candidates.push(s);
    }
    for key in ["workspaceFolders", "roots"] {
        if let Some(items) = map.get(key).and_then(JsonValue::as_array) {
            for item in items {
                if let Some(obj) = item.as_object() {
                    if let Some(s) = obj.get("uri").and_then(JsonValue::as_str) {
                        candidates.push(s);
                    } else if let Some(s) = obj.get("path").and_then(JsonValue::as_str) {
                        candidates.push(s);
                    }
                }
            }
        }
    }
    candidates
        .into_iter()
        .find_map(|raw| valid_root_candidate(raw, launch_cwd, contained_root.as_deref()))
}

fn active_project_root_canon(launch_root: &Path, launch_root_canon: &Path) -> Option<PathBuf> {
    if launch_root_canon == Path::new("/") {
        return None;
    }
    if AICE_MARKERS.iter().any(|m| launch_root.join(m).exists()) {
        return Some(launch_root_canon.to_path_buf());
    }
    let home_canon = std::env::var_os("HOME").and_then(|h| std::fs::canonicalize(h).ok());
    if home_canon.as_deref() == Some(launch_root_canon) {
        return None;
    }
    let tmp_canon = std::fs::canonicalize(std::env::temp_dir()).ok();
    if tmp_canon.as_deref() == Some(launch_root_canon)
        || matches!(launch_root_canon.to_str(), Some("/tmp" | "/var/tmp"))
    {
        return None;
    }
    if PROJECT_MARKERS.iter().any(|m| launch_root.join(m).exists()) {
        return Some(launch_root_canon.to_path_buf());
    }
    None
}

fn valid_root_candidate(
    raw: &str,
    launch_cwd: &Path,
    contained_root: Option<&Path>,
) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let path_str = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("file://") {
        let rest = &trimmed[7..];
        let local = if rest.len() >= 9 && rest[..9].eq_ignore_ascii_case("localhost") {
            &rest[9..]
        } else {
            rest
        };
        let decoded = percent_decode(local)?;
        let translated = translate_wsl_windows_path(&decoded);
        if !translated.starts_with('/') {
            return None;
        }
        translated
    } else {
        translate_wsl_windows_path(trimmed)
    };
    let raw_path = PathBuf::from(path_str);
    let joined = if raw_path.is_absolute() {
        raw_path
    } else {
        launch_cwd.join(raw_path)
    };
    let canon = std::fs::canonicalize(&joined).ok()?;
    if !canon.is_dir() || is_blocked_system_root(&canon) {
        return None;
    }
    if let Some(root) = contained_root
        && !starts_with_contained(&canon, root)
    {
        return None;
    }
    Some(canon)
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

fn is_blocked_system_root(canon: &Path) -> bool {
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
    BLOCKED_SYSTEM_ROOTS
        .iter()
        .any(|prefix| canon.starts_with(prefix))
}
