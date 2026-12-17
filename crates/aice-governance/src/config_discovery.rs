use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use crate::config_idioms::{
    IDIOMS_CONFIG_FILE, find_idioms_config_path, load_idioms_config_raw,
};
use crate::config_idioms::merge_companion_idioms;
pub use crate::config_jsonc::{strip_jsonc_comments, strip_jsonc_comments_checked};
pub(crate) use crate::config_jsonc::parse_jsonc_object_file;
use crate::json::JsonValue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiceMode {
    SideBySide,
    Isolated,
    Twinless,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AiceSurfaceMode {
    #[default]
    Cli,
    Mcp,
    Both,
}

impl AiceSurfaceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Mcp => "mcp",
            Self::Both => "both",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cli" => Some(Self::Cli),
            "mcp" => Some(Self::Mcp),
            "both" => Some(Self::Both),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AiceConfig {
    pub enabled: bool,
    pub mode: AiceMode,
    pub surface_mode: AiceSurfaceMode,
    pub source_dir: String,
    pub out_dir: String,
    pub target_language: String,
    pub isolated: bool,
    pub watermark: bool,
    pub idioms_enabled: bool,
    pub idioms_config_path: Option<PathBuf>,
    pub allowed_read_roots: Vec<PathBuf>,
    pub extra_fields: BTreeMap<String, JsonValue>,
}

impl Default for AiceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: AiceMode::SideBySide,
            surface_mode: AiceSurfaceMode::Cli,
            source_dir: "src".to_string(),
            out_dir: ".aice-build".to_string(),
            target_language: "typescript".to_string(),
            isolated: false,
            watermark: true,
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

fn walk_markers(initial: &Path, pred: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let home_dir = std::env::var_os("HOME").map(PathBuf::from);
    let home_canon = home_dir.as_deref().and_then(|h| std::fs::canonicalize(h).ok());
    let tmp_root = std::env::temp_dir();
    let tmp_canon = std::fs::canonicalize(&tmp_root).ok();
    let mut cur = initial.to_path_buf();
    loop {
        if cur != initial
            && (home_dir.as_ref().is_some_and(|h| *h == cur)
                || home_canon.as_ref().is_some_and(|h| *h == cur)
                || cur == Path::new("/")
                || cur == Path::new("/home")
                || cur == Path::new("/Users")
                || cur == Path::new("/tmp")
                || cur == Path::new("/var/tmp")
                || cur == tmp_root
                || tmp_canon.as_ref().is_some_and(|t| *t == cur)
                || is_wsl_mount_boundary(&cur))
        {
            return None;
        }
        if cur != Path::new("/") && pred(&cur) {
            return Some(cur);
        }
        if !cur.pop() {
            return None;
        }
    }
}

pub fn find_project_root(start: &Path) -> PathBuf {
    const FALLBACK_MARKERS: [&str; 6] = [
        "package.json", "composer.json", "Cargo.toml", "go.mod", "pyproject.toml", ".git",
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
    if let Some(root) = walk_markers(&initial, has_explicit_aice_marker) {
        return root;
    }
    if let Some(root) = walk_markers(&initial, |d| FALLBACK_MARKERS.iter().any(|m| d.join(m).exists())) {
        return root;
    }
    if let Some(name) = initial.file_name().and_then(|n| n.to_str())
        && (name == "src" || name == "tests")
        && let Some(parent) = initial.parent()
        && parent.join("src").exists()
        && parent.join("tests").exists()
    {
        return parent.to_path_buf();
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

pub fn discover_config_checked(project_root: &Path) -> Result<AiceConfig, String> {
    let raw_map = load_primary_map(project_root)?;
    let mut cfg = AiceConfig::default();
    let explicit_idioms_enabled = if let Some(map) = raw_map {
        apply_config_map(&mut cfg, &map)?
    } else {
        if project_root.join(".aice-build").exists() {
            cfg.mode = AiceMode::Isolated;
            cfg.isolated = true;
        }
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
            "side-by-side" => cfg.mode = AiceMode::SideBySide,
            "isolated" => cfg.mode = AiceMode::Isolated,
            "twinless" => cfg.mode = AiceMode::Twinless,
            other => return Err(format!("Invalid mode: '{other}'")),
        }
    }
    if let Some(v) = map.get("isolated") {
        cfg.isolated = v.as_bool().ok_or("Invalid isolated: expected boolean")?;
        if !map.contains_key("mode") {
            cfg.mode = if cfg.isolated { AiceMode::Isolated } else { AiceMode::SideBySide };
        }
    } else if map.contains_key("mode") {
        cfg.isolated = cfg.mode == AiceMode::Isolated;
    }
    if let Some(v) = map.get("sourceDir") {
        cfg.source_dir = v.as_str().ok_or("Invalid sourceDir: expected string")?.to_string();
    }
    if let Some(v) = map.get("outDir") {
        cfg.out_dir = v.as_str().ok_or("Invalid outDir: expected string")?.to_string();
    }
    if let Some(v) = map.get("targetLanguage") {
        cfg.target_language = v.as_str().ok_or("Invalid targetLanguage: expected string")?.to_string();
    }
    if let Some(v) = map.get("watermark") {
        cfg.watermark = v.as_bool().ok_or("Invalid watermark: expected boolean")?;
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
        if !matches!(
            k.as_str(),
            "enabled" | "mode" | "sourceDir" | "outDir"
                | "targetLanguage" | "isolated" | "watermark" | "allowedReadRoots"
        ) {
            cfg.extra_fields.insert(k.clone(), v.clone());
        }
    }
    Ok(explicit_idioms_enabled)
}
