use std::path::{Path, PathBuf};

use crate::config_discovery::{AiceConfig, AiceSurfaceMode};
use crate::json::escape_json_str;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigPatch {
    pub enabled: Option<bool>,
    pub surface_mode: Option<AiceSurfaceMode>,
    pub strip_legacy_keys: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStatusReport {
    pub project_root: PathBuf,
    pub enabled: bool,
    pub mode: AiceSurfaceMode,
}

impl ProjectStatusReport {
    pub fn from_config(project_root: &Path, cfg: &AiceConfig) -> Self {
        Self {
            project_root: project_root.to_path_buf(),
            enabled: cfg.enabled,
            mode: cfg.surface_mode,
        }
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::from("{\n  \"projectRoot\": ");
        escape_json_str(&self.project_root.display().to_string(), &mut out);
        out.push_str(&format!(",\n  \"enabled\": {},\n  \"mode\": ", self.enabled));
        escape_json_str(self.mode.as_str(), &mut out);
        out.push_str("\n}\n");
        out
    }

    pub fn format_status_text(&self) -> String {
        format!(
            "\n=== AICE Project Config: {} ===\n  AICE Status:    {}\n  AICE Mode:      {}\n",
            self.project_root.display(),
            if self.enabled { "ENABLED" } else { "DISABLED (opt-out)" },
            self.mode.as_str()
        )
    }
}
