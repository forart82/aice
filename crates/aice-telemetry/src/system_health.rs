use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use aice_governance::{escape_json_str, load_config};

use crate::patterns::RawProblemEvent;
use crate::problems_types::{ProblemKind, ProblemOccurrence};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConversationDbStatus {
    pub status: String,
    pub db_bytes: u64,
    pub entries_loaded: usize,
    pub pages_read: usize,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemHealthWarningItem {
    pub code: String,
    pub severity: String,
    pub title: String,
    pub message: String,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemHealthWarnings {
    pub gemini_150_line_conflict: bool,
    pub disabled_projects: Vec<String>,
    pub conversation_db_status: ConversationDbStatus,
    pub active_hook_warning: Option<String>,
    pub warnings: Vec<SystemHealthWarningItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryCoverage {
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub total_error_rows: usize,
    pub benign_errors_excluded: usize,
    pub total_gain_rows: usize,
    pub total_routing_rows: usize,
    pub real_transcripts_scanned: usize,
    pub total_real_transcripts_found: usize,
    pub transcripts_indexed: usize,
    pub transcripts_total_real: usize,
    pub transcripts_pending: usize,
    pub backfill_complete: bool,
    pub transcript_index_mode: String,
    pub ephemeral_transcripts_skipped: usize,
    pub db_workspace_entries_loaded: usize,
    pub oldest_scanned_transcript_ms: u64,
}

fn file_mtime_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

fn detect_gemini_150_line_conflict(home: &Path) -> Option<(PathBuf, u64)> {
    for rel in [".gemini/GEMINI.md", ".gemini/antigravity-cli/GEMINI.md"] {
        let p = home.join(rel);
        let Ok(txt) = std::fs::read_to_string(&p) else { continue };
        let lower = txt.to_ascii_lowercase();
        let has_aice = lower.contains("aice:start") || lower.contains("aice_read");
        let has_150 = (lower.contains("150 lines") || lower.contains("over 150"))
            && (lower.contains("view_file") || lower.contains("start_line") || lower.contains("surgical file reads"));
        if has_aice && has_150 {
            return Some((p.clone(), file_mtime_ms(&p)));
        }
    }
    None
}

fn detect_active_hook(home: &Path) -> Option<(PathBuf, u64)> {
    for rel in [
        ".gemini/config/hooks.json",
        ".gemini/antigravity-cli/settings.json",
        ".claude/settings.json",
    ] {
        let p = home.join(rel);
        let Ok(txt) = std::fs::read_to_string(&p) else { continue };
        let lower = txt.to_ascii_lowercase();
        if lower.contains("--hook=active") || (lower.contains("aice agents hook") && !lower.contains("--hook=advisory") && !lower.contains("--hook=off")) {
            return Some((p.clone(), file_mtime_ms(&p)));
        }
    }
    None
}

pub fn evaluate_system_health(
    home_dir: Option<&Path>,
    observed_project_roots: &[String],
    db_status: ConversationDbStatus,
) -> SystemHealthWarnings {
    evaluate_system_health_with_events(home_dir, observed_project_roots, db_status).0
}

pub(crate) fn evaluate_system_health_with_events(
    home_dir: Option<&Path>,
    observed_project_roots: &[String],
    db_status: ConversationDbStatus,
) -> (SystemHealthWarnings, Vec<RawProblemEvent>) {
    let mut health = SystemHealthWarnings {
        conversation_db_status: db_status.clone(),
        ..SystemHealthWarnings::default()
    };
    let mut events = Vec::new();

    if let Some(home) = home_dir {
        if let Some((path, mtime_ms)) = detect_gemini_150_line_conflict(home) {
            health.gemini_150_line_conflict = true;
            let pstr = path.display().to_string();
            let msg = format!(
                "{pstr} mixes AICE MCP rules with a 150-line view_file slicing rule; this causes native bypass attempts and hook denials."
            );
            health.warnings.push(SystemHealthWarningItem {
                code: "gemini_150_line_conflict".into(),
                severity: "warning".into(),
                title: "GEMINI.md 150-line view_file rule conflicts with AICE".into(),
                message: msg.clone(),
                path: Some(pstr.clone()),
            });
            events.push(health_problem_event(
                "pat:config_and_rule_health:gemini_150_line_conflict",
                "GEMINI.md 150-line view_file rule conflicts with AICE",
                mtime_ms, "<global>", "global", &pstr, "config_health", msg,
            ));
        }

        if let Some((path, mtime_ms)) = detect_active_hook(home) {
            let pstr = path.display().to_string();
            let msg = format!(
                "Active pre-tool hook (--hook=active) configured in {pstr}: blocks native tools even in swarm/subagent sessions without MCP, causing denial storms & CLI fallback."
            );
            health.active_hook_warning = Some(msg.clone());
            health.warnings.push(SystemHealthWarningItem {
                code: "active_hook_warning".into(),
                severity: "warning".into(),
                title: "Active pre-tool hook (--hook=active) installed".into(),
                message: msg.clone(),
                path: Some(pstr.clone()),
            });
            events.push(health_problem_event(
                "pat:config_and_rule_health:active_hook_warning",
                "Active pre-tool hook (--hook=active) can trigger swarm denial storms",
                mtime_ms, "<global>", "global", &pstr, "hook_health", msg,
            ));
        }
    }

    let mut disabled_set = BTreeSet::new();
    for root in observed_project_roots {
        if root.is_empty() || root.starts_with('<') {
            continue;
        }
        let rp = Path::new(root);
        let cfg_file = rp.join("aice.config.json");
        if cfg_file.is_file() && !load_config(rp).enabled && disabled_set.insert(root.clone()) {
            let pname = rp.file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root");
            let mtime_ms = file_mtime_ms(&cfg_file);
            let msg = format!(
                "Project {root} opts out via aice.config.json ({{\"enabled\": false}}); global rules may trigger Turn-1 aice_read rejections."
            );
            events.push(health_problem_event(
                "pat:config_and_rule_health:disabled_projects",
                "Project opted out via aice.config.json (enabled: false)",
                mtime_ms, root, pname, &cfg_file.display().to_string(), "config_health", msg,
            ));
        }
    }
    if !disabled_set.is_empty() {
        health.disabled_projects = disabled_set.into_iter().collect();
        health.warnings.push(SystemHealthWarningItem {
            code: "disabled_projects".into(),
            severity: "info".into(),
            title: format!("{} project(s) opt out via aice.config.json", health.disabled_projects.len()),
            message: format!("Disabled projects: {}", health.disabled_projects.join(", ")),
            path: health.disabled_projects.first().cloned(),
        });
    }

    if matches!(db_status.status.as_str(), "error" | "fallback") {
        let msg = format!("conversation_summaries.db status={}: {}", db_status.status, db_status.message);
        health.warnings.push(SystemHealthWarningItem {
            code: "conversation_db_status".into(),
            severity: if db_status.status == "error" { "error" } else { "warning" }.into(),
            title: "Antigravity conversation_summaries.db reader degraded".into(),
            message: msg.clone(),
            path: None,
        });
        events.push(health_problem_event(
            "pat:config_and_rule_health:conversation_db_status",
            "Antigravity conversation_summaries.db workspace attribution degraded",
            0, "<global>", "global", "conversation_summaries.db", "db_health", msg,
        ));
    }

    (health, events)
}

#[allow(clippy::too_many_arguments)]
fn health_problem_event(
    fp: &str, title: &str, ts_ms: u64, root: &str, name: &str, file: &str, op: &str, message: String,
) -> RawProblemEvent {
    RawProblemEvent {
        fingerprint: fp.to_string(),
        title: title.to_string(),
        category: "config_and_rule_health".to_string(),
        kind: ProblemKind::SilentPattern,
        occurrence: ProblemOccurrence {
            timestamp_ms: ts_ms,
            project_root: root.to_string(),
            project_name: name.to_string(),
            file_path: file.to_string(),
            operation: op.to_string(),
            surface: "config".to_string(),
            agent: "system".to_string(),
            aice_version: None,
            wasted_tokens: 0,
            extra_turns: 0,
            message,
            turn_replay: Vec::new(),
        },
    }
}

pub(crate) fn write_history_coverage_json(c: &HistoryCoverage, out: &mut String) {
    let _ = write!(
        out,
        "{{\"firstSeenMs\":{},\"lastSeenMs\":{},\"totalErrorRows\":{},\"benignErrorsExcluded\":{},\"totalGainRows\":{},\"totalRoutingRows\":{},\"realTranscriptsScanned\":{},\"totalRealTranscriptsFound\":{},\"transcriptsIndexed\":{},\"transcriptsTotalReal\":{},\"transcriptsPending\":{},\"backfillComplete\":{},\"transcriptIndexMode\":",
        c.first_seen_ms, c.last_seen_ms, c.total_error_rows, c.benign_errors_excluded,
        c.total_gain_rows, c.total_routing_rows, c.real_transcripts_scanned,
        c.total_real_transcripts_found, c.transcripts_indexed, c.transcripts_total_real,
        c.transcripts_pending, c.backfill_complete
    );
    let mode = if c.transcript_index_mode.is_empty() { "full_incremental" } else { &c.transcript_index_mode };
    escape_json_str(mode, out);
    let _ = write!(
        out,
        ",\"ephemeralTranscriptsSkipped\":{},\"dbWorkspaceEntriesLoaded\":{},\"oldestScannedTranscriptMs\":{}}}",
        c.ephemeral_transcripts_skipped, c.db_workspace_entries_loaded, c.oldest_scanned_transcript_ms
    );
}

pub(crate) fn write_system_health_json(h: &SystemHealthWarnings, out: &mut String) {
    let _ = write!(out, "{{\"gemini150LineConflict\":{},\"disabledProjects\":[", h.gemini_150_line_conflict);
    for (i, p) in h.disabled_projects.iter().enumerate() {
        if i > 0 { out.push(','); }
        escape_json_str(p, out);
    }
    out.push_str("],\"conversationDbStatus\":{\"status\":");
    escape_json_str(&h.conversation_db_status.status, out);
    let _ = write!(
        out,
        ",\"dbBytes\":{},\"entriesLoaded\":{},\"pagesRead\":{},\"message\":",
        h.conversation_db_status.db_bytes, h.conversation_db_status.entries_loaded, h.conversation_db_status.pages_read
    );
    escape_json_str(&h.conversation_db_status.message, out);
    out.push_str("},\"activeHookWarning\":");
    match h.active_hook_warning.as_deref() {
        Some(s) => escape_json_str(s, out),
        None => out.push_str("null"),
    }
    out.push_str(",\"warnings\":[");
    for (i, w) in h.warnings.iter().enumerate() {
        if i > 0 { out.push(','); }
        out.push_str("{\"code\":");
        escape_json_str(&w.code, out);
        out.push_str(",\"severity\":");
        escape_json_str(&w.severity, out);
        out.push_str(",\"title\":");
        escape_json_str(&w.title, out);
        out.push_str(",\"message\":");
        escape_json_str(&w.message, out);
        out.push_str(",\"path\":");
        match w.path.as_deref() {
            Some(p) => escape_json_str(p, out),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push_str("]}");
}
