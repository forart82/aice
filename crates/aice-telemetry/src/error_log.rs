use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aice_governance::{JsonValue, escape_json_str, find_project_root, parse_json};

use crate::env::{
    detect_caller_agent_with, is_ephemeral_path, is_ephemeral_workspace_with,
    resolve_effective_project_root, resolve_errors_path_with, std_env,
};
use crate::error_norm::classify_friction_cause_ext;
use crate::ledger::{append_jsonl_line_checked, is_telemetry_suppressed, stream_jsonl_lines};
use crate::project_filter::{ProjectFilterMatcher, disambiguate_bare_project_filter};
use crate::time_hash::{current_epoch_ms, parse_iso_to_epoch_ms};

pub const MAX_ERROR_MESSAGE_CHARS: usize = 16_384;
pub const LEGACY_ERROR_MESSAGE_CAP: usize = 1_000;

pub fn is_legacy_truncated_error_message(error_message: &str) -> bool {
    error_message.chars().count() == LEGACY_ERROR_MESSAGE_CAP
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryErrorEvent {
    pub timestamp_ms: u64,
    pub project_root: String,
    pub project_name: String,
    pub file_path: String,
    pub operation: String,
    pub surface: String,
    pub agent: String,
    pub error_message: String,
    pub wasted_input_tokens: Option<usize>,
    pub aice_version: Option<String>,
}

pub struct RecordTelemetryErrorInput<'a> {
    pub target_path: Option<&'a Path>,
    pub project_root: Option<&'a Path>,
    pub file_path: Option<&'a str>,
    pub operation: &'a str,
    pub surface: &'a str,
    pub agent: Option<&'a str>,
    pub error_message: &'a str,
    pub wasted_input_tokens: Option<usize>,
    pub explicit_telemetry_path: Option<&'a Path>,
}

impl TelemetryErrorEvent {
    pub fn to_json_line(&self) -> String {
        let mut out = String::from("{");
        out.push_str(&format!("\"timestamp\":{},\"projectRoot\":", self.timestamp_ms));
        escape_json_str(&self.project_root, &mut out);
        out.push_str(",\"projectName\":");
        escape_json_str(&self.project_name, &mut out);
        out.push_str(",\"filePath\":");
        escape_json_str(&self.file_path, &mut out);
        out.push_str(",\"operation\":");
        escape_json_str(&self.operation, &mut out);
        out.push_str(",\"surface\":");
        escape_json_str(&self.surface, &mut out);
        out.push_str(",\"agent\":");
        escape_json_str(&self.agent, &mut out);
        out.push_str(",\"errorMessage\":");
        let clipped: String = self.error_message.chars().take(MAX_ERROR_MESSAGE_CHARS).collect();
        escape_json_str(&clipped, &mut out);
        if let Some(wi) = self.wasted_input_tokens {
            out.push_str(&format!(",\"wastedInputTokens\":{wi}"));
        }
        if let Some(ref v) = self.aice_version
            && !v.trim().is_empty()
        {
            out.push_str(",\"aiceVersion\":");
            escape_json_str(v, &mut out);
        }
        out.push('}');
        out
    }

    pub fn from_json_line(line: &str) -> Option<Self> {
        let val = parse_json(line.trim()).ok()?;
        let map = val.as_object()?;
        let ts_ms = match map.get("timestamp").or_else(|| map.get("t")) {
            Some(JsonValue::Number(n)) if n.is_finite() && *n >= 0.0 => *n as u64,
            Some(JsonValue::String(s)) => parse_iso_to_epoch_ms(s).unwrap_or(0),
            _ => 0,
        };
        let operation = map.get("operation").and_then(JsonValue::as_str)?.to_string();
        let error_message = map.get("errorMessage").and_then(JsonValue::as_str)?.to_string();
        let project_root = map.get("projectRoot").and_then(JsonValue::as_str).unwrap_or("").to_string();
        let project_name = map
            .get("projectName")
            .and_then(JsonValue::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                Path::new(&project_root)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("root")
                    .to_string()
            });
        Some(Self {
            timestamp_ms: ts_ms,
            project_root,
            project_name,
            file_path: map.get("filePath").and_then(JsonValue::as_str).unwrap_or("<stdin>").to_string(),
            operation,
            surface: map.get("surface").and_then(JsonValue::as_str).unwrap_or("cli").to_string(),
            agent: map.get("agent").and_then(JsonValue::as_str).unwrap_or("cli").to_string(),
            error_message,
            wasted_input_tokens: map.get("wastedInputTokens").and_then(JsonValue::as_u64).map(|v| v as usize),
            aice_version: map
                .get("aiceVersion")
                .or_else(|| map.get("v"))
                .and_then(JsonValue::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string),
        })
    }
}

pub(crate) fn append_error_event_to(path: &Path, event: &TelemetryErrorEvent) -> std::io::Result<bool> {
    append_jsonl_line_checked(path, event.to_json_line())
}

pub fn record_error_event(input: &RecordTelemetryErrorInput<'_>) -> Option<TelemetryErrorEvent> {
    record_error_event_with(input, &std_env)
}

pub fn record_error_event_with(
    input: &RecordTelemetryErrorInput<'_>,
    env_fn: &dyn Fn(&str) -> Option<String>,
) -> Option<TelemetryErrorEvent> {
    if is_telemetry_suppressed() {
        return None;
    }
    let raw_root = input
        .project_root
        .map(Path::to_path_buf)
        .or_else(|| input.target_path.map(find_project_root))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let root = resolve_effective_project_root(&raw_root);
    if is_ephemeral_workspace_with(None, Some(&root), input.target_path, input.explicit_telemetry_path, env_fn) {
        return None;
    }
    let project_name = root.file_name().and_then(|n| n.to_str()).unwrap_or("root").to_string();
    let file_path = input.file_path.map(str::to_string).unwrap_or_else(|| {
        input
            .target_path
            .and_then(|p| p.strip_prefix(&root).ok().or(Some(p)))
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "<stdin>".to_string())
    });
    let event = TelemetryErrorEvent {
        timestamp_ms: current_epoch_ms(),
        project_root: root.display().to_string(),
        project_name,
        file_path,
        operation: input.operation.to_string(),
        surface: input.surface.to_string(),
        agent: input
            .agent
            .map(str::to_string)
            .unwrap_or_else(|| detect_caller_agent_with(input.surface, env_fn)),
        error_message: input.error_message.chars().take(MAX_ERROR_MESSAGE_CHARS).collect(),
        wasted_input_tokens: input.wasted_input_tokens.filter(|&w| w > 0),
        aice_version: Some(env!("CARGO_PKG_VERSION").to_string()),
    };
    let path = resolve_errors_path_with(input.explicit_telemetry_path, env_fn);
    match append_error_event_to(&path, &event) {
        Ok(true) => Some(event),
        _ => None,
    }
}

pub fn is_benign_non_error_message(error_text: &str) -> bool {
    let lower = error_text.trim().to_ascii_lowercase();
    lower.is_empty()
        || matches!(lower.as_str(), "ok" | "none" | "benign")
        || lower.starts_with("benign:")
        || lower.starts_with("benign ")
        || lower.starts_with("[benign]")
        || (lower.contains("method not found") && lower.contains("server/discover"))
}

pub fn load_telemetry_errors(
    project_filter: Option<&str>,
    explicit_telemetry_path: Option<&Path>,
) -> Vec<TelemetryErrorEvent> {
    let err_path = resolve_errors_path_with(explicit_telemetry_path, &std_env);
    let mut raw_events = Vec::new();
    let _ = stream_jsonl_lines(&err_path, |line| {
        if let Some(ev) = TelemetryErrorEvent::from_json_line(line) {
            raw_events.push(ev);
        }
    });
    let Some(f) = project_filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return raw_events;
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let disambig = disambiguate_bare_project_filter(
        f,
        &cwd,
        raw_events
            .iter()
            .map(|e| (e.project_root.as_str(), e.project_name.as_str(), e.timestamp_ms)),
    );
    let mut matcher = ProjectFilterMatcher::new(f, &cwd, disambig);
    raw_events
        .into_iter()
        .filter(|ev| matcher.matches(&ev.project_root, &ev.project_name))
        .collect()
}

pub fn load_non_benign_errors_by_project(
    ledger_path: &Path,
    drop_ephemeral: bool,
) -> BTreeMap<String, Vec<TelemetryErrorEvent>> {
    let mut by_root: BTreeMap<String, Vec<TelemetryErrorEvent>> = BTreeMap::new();
    let mut candidates = Vec::new();
    if let Some(env_err) = std_env("AICE_TELEMETRY_ERRORS_PATH") {
        candidates.push(PathBuf::from(env_err));
    }
    if let Some(parent) = ledger_path.parent() {
        candidates.push(parent.join("errors.jsonl"));
    }
    let mut seen = Vec::new();
    for cand in candidates {
        if seen.contains(&cand) || !cand.is_file() {
            continue;
        }
        seen.push(cand.clone());
        let _ = stream_jsonl_lines(&cand, |line| {
            let Some(ev) = TelemetryErrorEvent::from_json_line(line) else {
                return;
            };
            if is_benign_non_error_message(&ev.error_message) {
                return;
            }
            if drop_ephemeral
                && !ev.project_root.is_empty()
                && is_ephemeral_path(Path::new(&ev.project_root))
            {
                return;
            }
            let key = if ev.project_root.is_empty() {
                "<unknown>".to_string()
            } else {
                ev.project_root.clone()
            };
            by_root.entry(key).or_default().push(ev);
        });
    }
    by_root
}

pub fn classify_friction_cause(error_text: &str) -> &'static str {
    classify_friction_cause_ext(error_text)
}
