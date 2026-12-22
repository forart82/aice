use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use crate::config_idioms::{
    IDIOMS_CONFIG_FILE, find_idioms_config_path, load_idioms_config_raw,
};
use crate::config_idioms::merge_companion_idioms;
pub use crate::config_jsonc::{strip_jsonc_comments, strip_jsonc_comments_checked};
pub(crate) use crate::config_jsonc::parse_jsonc_object_file;
use crate::json::JsonValue;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AiceSurfaceMode {
    #[default]
    Cli,
    Mcp,
    Both,
}

impl AiceSurfaceMode {
    pub fn as_str(self) -> &'static str {
        match self { Self::Cli => "cli", Self::Mcp => "mcp", Self::Both => "both" }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cli" => Some(Self::Cli), "mcp" => Some(Self::Mcp), "both" => Some(Self::Both), _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AiceConfig {
    pub enabled: bool,
    pub surface_mode: AiceSurfaceMode,
    pub idioms_enabled: bool,
    pub idioms_config_path: Option<PathBuf>,
    pub allowed_read_roots: Vec<PathBuf>,
    pub extra_fields: BTreeMap<String, JsonValue>,
}

impl Default for AiceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            surface_mode: AiceSurfaceMode::Cli,
            idioms_enabled: false,
            idioms_config_path: None,
            allowed_read_roots: Vec::new(),
            extra_fields: BTreeMap::new(),
        }
    }
}

fn has_explicit_aice_marker(dir: &Path) -> bool {
    if ["aice.config.json", ".aicerc", ".aice-build", IDIOMS_CONFIG_FILE]
        .iter()
        .any(|m| dir.join(m).exists())
    {
        return true;
    }
    let pkg = dir.join("package.json");
    pkg.is_file()
        && parse_jsonc_object_file(&pkg, false)
            .is_ok_and(|m| m.get("aice").is_some_and(|v| v.as_object().is_some()))
}

struct WalkBounds {
    home_dir: Option<PathBuf>,
    home_canon: Option<PathBuf>,
    tmp_root: PathBuf,
    tmp_canon: Option<PathBuf>,
}

impl WalkBounds {
    fn current() -> Self {
        let home_dir = std::env::var_os("HOME").map(PathBuf::from);
        let home_canon = home_dir.as_deref().and_then(|h| std::fs::canonicalize(h).ok());
        let tmp_root = std::env::temp_dir();
        let tmp_canon = std::fs::canonicalize(&tmp_root).ok();
        Self { home_dir, home_canon, tmp_root, tmp_canon }
    }

    fn is_stop(&self, dir: &Path) -> bool {
        self.home_dir.as_deref() == Some(dir) || self.home_canon.as_deref() == Some(dir)
            || dir == self.tmp_root || self.tmp_canon.as_deref() == Some(dir)
            || matches!(dir.to_str(), Some("/" | "/home" | "/Users" | "/tmp" | "/var/tmp"))
            || is_wsl_mount_boundary(dir)
    }
}

fn is_inside_node_modules(dir: &Path) -> bool {
    dir.components().any(|c| c.as_os_str() == "node_modules")
}

fn is_inside_test_fixtures(dir: &Path) -> bool {
    let mut saw_tests = false;
    for c in dir.components() {
        let Some(s) = c.as_os_str().to_str() else { continue; };
        if matches!(s, "tests" | "test" | "__tests__") {
            saw_tests = true;
        } else if saw_tests && matches!(s, "fixtures" | "fixture" | "__fixtures__") {
            return true;
        }
    }
    false
}

fn is_cargo_workspace_root(dir: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
        return false;
    };
    raw.lines().any(|line| {
        let t = line.trim();
        t == "[workspace]"
            || (t.starts_with("[workspace]") && t["[workspace]".len()..].trim_start().starts_with('#'))
            || t.starts_with("[workspace.")
    })
}

fn strip_node_modules_ancestor(dir: &Path) -> Option<PathBuf> {
    let mut cur = dir.to_path_buf();
    let mut found_nm = false;
    while is_inside_node_modules(&cur) {
        found_nm = true;
        if !cur.pop() {
            return None;
        }
    }
    found_nm.then_some(cur)
}

fn walk_markers(
    initial: &Path, bounds: &WalkBounds, outermost: bool, pred: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut cur = initial.to_path_buf();
    let mut best = None;
    loop {
        if cur != initial && bounds.is_stop(&cur) {
            return best;
        }
        if !bounds.is_stop(&cur) && pred(&cur) {
            if !outermost {
                return Some(cur);
            }
            best = Some(cur.clone());
        }
        if !cur.pop() {
            return best;
        }
    }
}

pub fn find_project_root(start: &Path) -> PathBuf {
    const FALLBACK_MARKERS: [&str; 5] = [
        "package.json", "composer.json", "Cargo.toml", "go.mod", "pyproject.toml",
    ];
    let abs_start = if start.is_absolute() {
        start.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(start)
    } else {
        start.to_path_buf()
    };
    let initial = if abs_start.is_file() || (!abs_start.exists() && abs_start.extension().is_some()) {
        abs_start.parent().unwrap_or(&abs_start).to_path_buf()
    } else {
        abs_start
    };
    let bounds = WalkBounds::current();
    // Pass 1: Explicit AICE configuration markers (highest precedence for opt-out/overrides).
    if let Some(root) = walk_markers(&initial, &bounds, false, |d| {
        !is_inside_node_modules(d) && has_explicit_aice_marker(d)
    }) {
        return root;
    }
    // Pass 2: Enclosing Git repository or worktree root (`.git` dir or file).
    if let Some(root) = walk_markers(&initial, &bounds, false, |d| {
        !is_inside_node_modules(d) && !is_inside_test_fixtures(d) && d.join(".git").exists()
    }) {
        return root;
    }
    // Pass 3: Outermost enclosing Cargo `[workspace]` root (for non-git Cargo workspaces).
    if let Some(root) = walk_markers(&initial, &bounds, true, |d| {
        !is_inside_node_modules(d) && !is_inside_test_fixtures(d) && is_cargo_workspace_root(d)
    }) {
        return root;
    }
    // Pass 4: Innermost fallback manifest outside `node_modules` and `tests/*/fixtures`.
    if let Some(root) = walk_markers(&initial, &bounds, false, |d| {
        !is_inside_node_modules(d)
            && !is_inside_test_fixtures(d)
            && FALLBACK_MARKERS.iter().any(|m| d.join(m).exists())
    }) {
        return root;
    }
    if let Some(name) = initial.file_name().and_then(|n| n.to_str())
        && (name == "src" || name == "tests")
        && let Some(parent) = initial.parent()
        && !bounds.is_stop(parent)
        && !is_inside_node_modules(parent)
        && parent.join("src").exists()
        && parent.join("tests").exists()
    {
        return parent.to_path_buf();
    }
    if let Some(outside_nm) = strip_node_modules_ancestor(&initial)
        && !bounds.is_stop(&outside_nm)
    {
        return outside_nm;
    }
    initial
}

fn is_wsl_mount_boundary(dir: &Path) -> bool {
    let s = dir.to_string_lossy();
    let b = s.as_bytes();
    b == b"/mnt"
        || b == b"/mnt/wsl"
        || (b.len() == 6 && &b[..5] == b"/mnt/" && b[5].is_ascii_alphabetic())
}

pub(crate) fn discover_config_checked(project_root: &Path) -> Result<AiceConfig, String> {
    let raw_map = load_primary_map(project_root)?;
    let mut cfg = AiceConfig::default();
    let explicit_idioms_enabled = if let Some(map) = raw_map {
        apply_config_map(&mut cfg, &map)?
    } else {
        None
    };
    merge_companion_idioms(project_root, &mut cfg, explicit_idioms_enabled)?;
    Ok(cfg)
}

fn load_primary_map(project_root: &Path) -> Result<Option<BTreeMap<String, JsonValue>>, String> {
    for name in ["aice.config.json", ".aicerc"] {
        let path = project_root.join(name);
        if path.is_file() {
            return Ok(Some(parse_jsonc_object_file(&path, true)?));
        }
    }
    let pkg_path = project_root.join("package.json");
    if pkg_path.is_file() {
        let pkg = parse_jsonc_object_file(&pkg_path, false)?;
        if let Some(aice_val) = pkg.get("aice") {
            let Some(map) = aice_val.as_object() else {
                return Err(format!("Invalid \"aice\" field in {}: expected JSON object", pkg_path.display()));
            };
            return Ok(Some(map.clone()));
        }
    }
    Ok(None)
}

fn apply_config_map(
    cfg: &mut AiceConfig,
    map: &BTreeMap<String, JsonValue>,
) -> Result<Option<bool>, String> {
    if let Some(v) = map.get("enabled") {
        cfg.enabled = v.as_bool().ok_or("Invalid enabled: expected boolean")?;
    }
    if let Some(v) = map.get("mode") {
        match v.as_str().ok_or("Invalid mode: expected string")? {
            "cli" => cfg.surface_mode = AiceSurfaceMode::Cli,
            "mcp" => cfg.surface_mode = AiceSurfaceMode::Mcp,
            "both" => cfg.surface_mode = AiceSurfaceMode::Both,
            // Legacy build modes tolerated safely on load; stripped on save_config
            "side-by-side" | "isolated" | "twinless" => {}
            other => return Err(format!("Invalid mode: '{other}'")),
        }
    }
    if let Some(v) = map.get("allowedReadRoots") {
        let arr = v.as_array().ok_or("Invalid allowedReadRoots: expected array")?;
        cfg.allowed_read_roots = arr
            .iter()
            .filter_map(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
    }
    let explicit_idioms_enabled = if let Some(v) = map.get("idiomsEnabled") {
        Some(v.as_bool().ok_or("Invalid idiomsEnabled: expected boolean")?)
    } else {
        None
    };
    for (k, v) in map {
        if !matches!(k.as_str(), "enabled" | "mode" | "allowedReadRoots") {
            cfg.extra_fields.insert(k.clone(), v.clone());
        }
    }
    Ok(explicit_idioms_enabled)
}
