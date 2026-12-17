use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config_discovery::AiceConfig;
use crate::config_jsonc::parse_jsonc_object_file;
use crate::json::JsonValue;

pub const IDIOMS_CONFIG_FILE: &str = ".aice-idioms.json";

pub fn find_idioms_config_path(project_root: &Path) -> Option<PathBuf> {
    let candidate = project_root.join(IDIOMS_CONFIG_FILE);
    candidate.is_file().then_some(candidate)
}

pub fn load_idioms_config_raw(project_root: &Path) -> Result<Option<(PathBuf, String)>, String> {
    let Some(path) = find_idioms_config_path(project_root) else {
        return Ok(None);
    };
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    Ok(Some((path, raw)))
}

pub(crate) fn merge_companion_idioms(
    project_root: &Path,
    cfg: &mut AiceConfig,
    explicit_primary_enabled: Option<bool>,
) -> Result<(), String> {
    let Some(path) = find_idioms_config_path(project_root) else {
        cfg.idioms_config_path = None;
        cfg.idioms_enabled = explicit_primary_enabled.unwrap_or(false);
        return Ok(());
    };

    let companion = parse_jsonc_object_file(&path, true)?;
    cfg.idioms_config_path = Some(path.clone());

    let companion_enabled = if let Some(v) = companion.get("idiomsEnabled") {
        Some(v.as_bool().ok_or_else(|| {
            format!("Invalid idiomsEnabled in {}: expected boolean", path.display())
        })?)
    } else if let Some(v) = companion.get("enabled") {
        Some(v.as_bool().ok_or_else(|| {
            format!("Invalid enabled in {}: expected boolean", path.display())
        })?)
    } else {
        None
    };

    cfg.idioms_enabled = match (companion_enabled, explicit_primary_enabled) {
        (Some(flag), _) => flag,
        (None, Some(false)) => false,
        (None, _) => true,
    };

    let mut merged: BTreeMap<String, JsonValue> = match cfg.extra_fields.get("idioms") {
        Some(JsonValue::Object(map)) => map.clone(),
        Some(_) => return Err("Invalid idioms in config: expected JSON object".to_string()),
        None => BTreeMap::new(),
    };

    let mut companion_had_idioms = false;
    if let Some(val) = companion.get("idioms") {
        let map = val.as_object().ok_or_else(|| {
            format!("Invalid idioms in {}: expected JSON object", path.display())
        })?;
        companion_had_idioms = true;
        for (k, v) in map {
            merged.insert(k.clone(), v.clone());
        }
    } else {
        for (k, v) in &companion {
            if !matches!(
                k.as_str(),
                "idiomsEnabled" | "enabled" | "version" | "$schema" | "schema"
            ) {
                companion_had_idioms = true;
                merged.insert(k.clone(), v.clone());
            }
        }
    }

    if companion_had_idioms || !merged.is_empty() {
        cfg.extra_fields
            .insert("idioms".to_string(), JsonValue::Object(merged));
    }
    if let Some(flag) = companion_enabled {
        cfg.extra_fields
            .insert("idiomsEnabled".to_string(), JsonValue::Bool(flag));
    }
    Ok(())
}
