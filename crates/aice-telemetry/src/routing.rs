use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aice_governance::{JsonValue, escape_json_str, parse_json};

use crate::economics::calc_pct;
use crate::record::TelemetryEvent;
use crate::time_hash::parse_iso_to_epoch_ms;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingEvent {
    pub timestamp_ms: u64,
    pub project_root: String,
    pub project_name: String,
    pub agent: String,
    pub tool: String,
    pub target: String,
    pub routing: String,
    pub reason: String,
    pub voluntary: bool,
    pub surface: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoutingStats {
    pub direct_ops: usize,
    pub hook_routed_ops: usize,
    pub hook_blocked_ops: usize,
    /// Actionable fallbacks (`subagent_no_aice`, `cross_repo_read`, `unknown`, etc.).
    pub fallback_ops: usize,
    /// Expected/configured bypasses (`disabled_project`, `multimodal_or_binary`, `external_path`, `exempt_aice_file`, `shell_read_passthrough`).
    pub expected_bypass_ops: usize,
    pub total_fallback_ops: usize,
    pub direct_pct: f64,
    pub non_voluntary_pct: f64,
    /// Headline Actionable Fallback Rate (over aligned `>= routing_window_start_ms` window).
    pub fallback_pct: f64,
    pub routing_window_start_ms: Option<u64>,
    pub fallback_reasons: BTreeMap<String, usize>,
    pub actionable_fallback_reasons: BTreeMap<String, usize>,
    pub expected_bypass_reasons: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutingHealthSummary {
    pub routing_path: PathBuf,
    pub exists: bool,
    pub parent_writable: bool,
    pub readable: bool,
    pub writable: bool,
    pub event_count: usize,
    pub stats: RoutingStats,
}

pub fn is_expected_bypass_reason(reason: &str) -> bool {
    matches!(
        reason.trim().to_ascii_lowercase().as_str(),
        "disabled_project"
            | "multimodal_or_binary"
            | "external_path"
            | "exempt_aice_file"
            | "shell_read_passthrough"
            | "no_target"
            | "binary_file"
            | "unsupported_extension"
            | "non_file_command"
    )
}

impl RoutingEvent {
    pub fn to_json_line(&self) -> String {
        self.to_json_line_with_version(Some(env!("CARGO_PKG_VERSION")))
    }

    pub fn to_json_line_with_version(&self, aice_version: Option<&str>) -> String {
        let mut out = format!("{{\"timestamp\":{},\"projectRoot\":", self.timestamp_ms);
        escape_json_str(&self.project_root, &mut out);
        out.push_str(",\"projectName\":");
        escape_json_str(&self.project_name, &mut out);
        out.push_str(",\"agent\":");
        escape_json_str(&self.agent, &mut out);
        out.push_str(",\"tool\":");
        escape_json_str(&self.tool, &mut out);
        out.push_str(",\"target\":");
        escape_json_str(&self.target, &mut out);
        out.push_str(",\"routing\":");
        escape_json_str(&self.routing, &mut out);
        out.push_str(",\"reason\":");
        escape_json_str(&self.reason, &mut out);
        out.push_str(&format!(",\"voluntary\":{},\"surface\":", self.voluntary));
        escape_json_str(&self.surface, &mut out);
        if let Some(v) = aice_version.map(str::trim).filter(|s| !s.is_empty()) {
            out.push_str(",\"aiceVersion\":");
            escape_json_str(v, &mut out);
        }
        out.push('}');
        out
    }

    pub fn from_json_line(line: &str) -> Option<Self> {
        parse_routing_line_with_version(line).map(|(ev, _)| ev)
    }
}

pub fn parse_routing_line_with_version(line: &str) -> Option<(RoutingEvent, Option<String>)> {
    let val = parse_json(line.trim()).ok()?;
    let map = val.as_object()?;
    let routing = map.get("routing").and_then(JsonValue::as_str)?.trim().to_string();
    if routing.is_empty() {
        return None;
    }
    let timestamp_ms = match map.get("timestamp").or_else(|| map.get("t")) {
        Some(JsonValue::Number(n)) if n.is_finite() && *n >= 0.0 => *n as u64,
        Some(JsonValue::String(s)) => parse_iso_to_epoch_ms(s).unwrap_or(0),
        _ => 0,
    };
    let project_root = map.get("projectRoot").or_else(|| map.get("r")).and_then(JsonValue::as_str).unwrap_or("").to_string();
    let project_name = map.get("projectName").or_else(|| map.get("p")).and_then(JsonValue::as_str).filter(|s| !s.is_empty()).map(str::to_string)
        .unwrap_or_else(|| Path::new(&project_root).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root").to_string());
    let voluntary = map.get("voluntary").and_then(JsonValue::as_bool).unwrap_or_else(|| routing == "direct");
    let aice_version = map.get("aiceVersion").or_else(|| map.get("v")).and_then(JsonValue::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let ev = RoutingEvent {
        timestamp_ms, project_root, project_name,
        agent: map.get("agent").and_then(JsonValue::as_str).unwrap_or("hook").to_string(),
        tool: map.get("tool").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        target: map.get("target").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        routing,
        reason: map.get("reason").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        voluntary,
        surface: map.get("surface").and_then(JsonValue::as_str).unwrap_or("hook").to_string(),
    };
    Some((ev, aice_version))
}

pub fn compute_routing_stats(
    events: &[TelemetryEvent],
    routing_events: &[RoutingEvent],
) -> RoutingStats {
    compute_routing_stats_refs(events.iter(), routing_events.iter())
}

pub(crate) fn compute_routing_stats_refs<'a>(
    events: impl Iterator<Item = &'a TelemetryEvent>,
    routing_events: impl Iterator<Item = &'a RoutingEvent>,
) -> RoutingStats {
    let mut routing_direct = 0usize;
    let mut routing_hook_routed = 0usize;
    let mut hook_blocked_ops = 0usize;
    let mut actionable_fallback_ops = 0usize;
    let mut expected_bypass_ops = 0usize;
    let mut fallback_reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut actionable_reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut expected_reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut min_routing_ts = u64::MAX;

    for rev in routing_events {
        if rev.timestamp_ms > 0 {
            min_routing_ts = min_routing_ts.min(rev.timestamp_ms);
        }
        match rev.routing.as_str() {
            "direct" => routing_direct += 1,
            "hook_routed" => routing_hook_routed += 1,
            "hook_blocked" => hook_blocked_ops += 1,
            "fallback" => {
                let key = if rev.reason.trim().is_empty() {
                    "unknown".to_string()
                } else {
                    rev.reason.trim().to_string()
                };
                *fallback_reasons.entry(key.clone()).or_insert(0) += 1;
                if is_expected_bypass_reason(&key) {
                    expected_bypass_ops += 1;
                    *expected_reasons.entry(key).or_insert(0) += 1;
                } else {
                    actionable_fallback_ops += 1;
                    *actionable_reasons.entry(key).or_insert(0) += 1;
                }
            }
            _ => {}
        }
    }

    const ROUTING_SESSION_GRACE_MS: u64 = 30 * 60 * 1000;
    let window_start = (min_routing_ts != u64::MAX).then_some(min_routing_ts);
    let gains_cutoff = window_start.map(|ts| ts.saturating_sub(ROUTING_SESSION_GRACE_MS));
    let mut gains_direct = 0usize;
    let mut gains_hook_routed = 0usize;
    for ev in events {
        if ev.is_cli_error() {
            continue;
        }
        // Align gains to the overlapping routing era while keeping same-session direct ops
        // that executed before the session's first hook/fallback event (30-min session grace).
        if let Some(min_ts) = gains_cutoff
            && ev.timestamp_ms > 0
            && ev.timestamp_ms < min_ts
        {
            continue;
        }
        if ev.hook_routed { gains_hook_routed += 1; } else { gains_direct += 1; }
    }

    let direct_ops = gains_direct.max(routing_direct);
    let hook_routed_ops = gains_hook_routed.max(routing_hook_routed);
    finalize_routing_stats_full(
        direct_ops,
        hook_routed_ops,
        hook_blocked_ops,
        actionable_fallback_ops,
        expected_bypass_ops,
        window_start,
        fallback_reasons,
        actionable_reasons,
        expected_reasons,
    )
}

pub(crate) fn finalize_routing_stats(
    direct_ops: usize,
    hook_routed_ops: usize,
    hook_blocked_ops: usize,
    fallback_ops: usize,
    fallback_reasons: BTreeMap<String, usize>,
) -> RoutingStats {
    let mut actionable_reasons = BTreeMap::new();
    let mut expected_reasons = BTreeMap::new();
    let (mut act, mut exp) = (0usize, 0usize);
    for (k, v) in &fallback_reasons {
        if is_expected_bypass_reason(k) {
            exp += *v;
            expected_reasons.insert(k.clone(), *v);
        } else {
            act += *v;
            actionable_reasons.insert(k.clone(), *v);
        }
    }
    let eff_act = if fallback_reasons.is_empty() { fallback_ops } else { act };
    finalize_routing_stats_full(
        direct_ops,
        hook_routed_ops,
        hook_blocked_ops,
        eff_act,
        exp,
        None,
        fallback_reasons,
        actionable_reasons,
        expected_reasons,
    )
}

#[allow(clippy::too_many_arguments)]
fn finalize_routing_stats_full(
    direct_ops: usize,
    hook_routed_ops: usize,
    hook_blocked_ops: usize,
    actionable_fallback_ops: usize,
    expected_bypass_ops: usize,
    routing_window_start_ms: Option<u64>,
    fallback_reasons: BTreeMap<String, usize>,
    actionable_fallback_reasons: BTreeMap<String, usize>,
    expected_bypass_reasons: BTreeMap<String, usize>,
) -> RoutingStats {
    let total = direct_ops + hook_routed_ops + hook_blocked_ops + actionable_fallback_ops;
    let non_voluntary = hook_routed_ops + hook_blocked_ops;
    RoutingStats {
        direct_ops,
        hook_routed_ops,
        hook_blocked_ops,
        fallback_ops: actionable_fallback_ops,
        expected_bypass_ops,
        total_fallback_ops: actionable_fallback_ops + expected_bypass_ops,
        direct_pct: calc_pct(direct_ops as isize, total),
        non_voluntary_pct: calc_pct(non_voluntary as isize, total),
        fallback_pct: calc_pct(actionable_fallback_ops as isize, total),
        routing_window_start_ms,
        fallback_reasons,
        actionable_fallback_reasons,
        expected_bypass_reasons,
    }
}
