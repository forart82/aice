use std::path::{Path, PathBuf};

use crate::config_discovery::{AiceConfig, AiceSurfaceMode};
use crate::json::escape_json_str;
use crate::rules_sync::RulesSyncStatus;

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
    pub rules_synced: Option<bool>,
    pub rules_skipped_reason: Option<String>,
}

impl ProjectStatusReport {
    pub fn from_config(project_root: &Path, cfg: &AiceConfig) -> Self {
        Self {
            project_root: project_root.to_path_buf(),
            enabled: cfg.enabled,
            mode: cfg.surface_mode,
            rules_synced: None,
            rules_skipped_reason: None,
        }
    }

    pub fn with_sync(mut self, sync: &RulesSyncStatus) -> Self {
        self.rules_synced = Some(sync.updated);
        self.rules_skipped_reason = sync.skipped_reason.clone();
        self
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::from("{\n  \"projectRoot\": ");
        escape_json_str(&self.project_root.display().to_string(), &mut out);
        out.push_str(&format!(",\n  \"enabled\": {},\n  \"mode\": ", self.enabled));
        escape_json_str(self.mode.as_str(), &mut out);
        if let Some(synced) = self.rules_synced {
            out.push_str(&format!(",\n  \"rulesSynced\": {synced}"));
        }
        if let Some(ref reason) = self.rules_skipped_reason {
            out.push_str(",\n  \"rulesSkippedReason\": ");
            escape_json_str(reason, &mut out);
        }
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
