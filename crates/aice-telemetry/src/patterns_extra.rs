use std::collections::BTreeMap;

use crate::economics_dist::is_ranged_sliced_read;
use crate::economics_rollup::sanitize_error_wasted_tokens;
use crate::error_log::TelemetryErrorEvent;
use crate::patterns::{CLI_SPILL_BYTE_LIMIT, RawProblemEvent, gain_occ};
use crate::problems_types::{ProblemKind, ProblemOccurrence};
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;

const ROUTING_DENIAL_BUCKET_MS: u64 = 600_000;

pub(crate) fn detect_extra_gain_patterns(events: &[TelemetryEvent]) -> Vec<RawProblemEvent> {
    let mut out = Vec::new();
    let mut sliced_losses_by_proj: BTreeMap<&str, Vec<(&TelemetryEvent, usize)>> = BTreeMap::new();

    for ev in events {
        if ev.is_cli_error() {
            continue;
        }
        // 1. CLI output spill (surface == "cli", read-only, ac > 8,800; 0 fabricated waste/turns)
        if !ev.is_write && ev.surface == "cli" && ev.aice_chars > CLI_SPILL_BYTE_LIMIT {
            let op = ev.operation.as_str();
            out.push(RawProblemEvent {
                fingerprint: format!("pat:cli_output_spill:{op}"),
                title: format!("CLI output spill > 8.8KB ({op})"),
                category: "cli_output_spill".to_string(),
                kind: ProblemKind::SilentPattern,
                occurrence: gain_occ(
                    ev,
                    0,
                    0,
                    format!(
                        "CLI {op} emitted {} chars ({} tok) exceeding 8,800 B spill cap on {}",
                        ev.aice_chars, ev.aice_cl100k, ev.file_path
                    ),
                ),
            });
        }

        // 2. Sliced read framing bloat: scale min threshold by file_count (25*n + 25) AND > 10% of slice
        if is_ranged_sliced_read(ev) {
            let rn = ev.realistic_native();
            if ev.aice_cl100k > rn {
                let ov = ev.aice_cl100k - rn;
                let file_count = ev.multi_files.len().max(1);
                let min_ov = 25usize.saturating_mul(file_count).saturating_add(25);
                if ov > min_ov && ov.saturating_mul(100) > rn.saturating_mul(10) {
                    sliced_losses_by_proj
                        .entry(ev.project_root.as_str())
                        .or_default()
                        .push((ev, ov));
                }
            }
        }
    }

    for (_proj, items) in sliced_losses_by_proj {
        let losing_count = items.len();
        let mut overheads: Vec<usize> = items.iter().map(|(_, ov)| *ov).collect();
        overheads.sort_unstable();
        let median_ov = overheads[overheads.len() / 2];
        for (ev, ov) in items {
            let rn = ev.realistic_native();
            out.push(RawProblemEvent {
                fingerprint: "pat:sliced_read_framing_bloat".to_string(),
                title: "Sliced read framing bloat (ranged read AICE > native slice)".to_string(),
                category: "sliced_read_framing_bloat".to_string(),
                kind: ProblemKind::SilentPattern,
                occurrence: gain_occ(
                    ev,
                    ov,
                    0,
                    format!(
                        "Sliced {} on {} emitted {} tok vs slice {} tok (+{} tok overhead; {} losing slices, median +{} tok)",
                        ev.operation, ev.file_path, ev.aice_cl100k, rn, ov, losing_count, median_ov
                    ),
                ),
            });
        }
    }

    out
}

type VersionedRoutingRef<'a> = (&'a RoutingEvent, Option<&'a str>);

pub(crate) fn detect_routing_denial_storms(
    routing: &[RoutingEvent],
    versions: &[Option<String>],
) -> Vec<RawProblemEvent> {
    let mut buckets: BTreeMap<(&str, u64), Vec<VersionedRoutingRef<'_>>> = BTreeMap::new();
    for (idx, rev) in routing.iter().enumerate() {
        if rev.routing == "hook_blocked" {
            let win = rev.timestamp_ms / ROUTING_DENIAL_BUCKET_MS;
            let ver = versions.get(idx).and_then(|v| v.as_deref());
            buckets.entry((rev.project_root.as_str(), win)).or_default().push((rev, ver));
        }
    }
    let mut out = Vec::new();
    for ((_proj, _win), mut evs) in buckets {
        if evs.len() < 3 {
            continue;
        }
        evs.sort_by_key(|(e, _)| e.timestamp_ms);
        let (last, last_ver) = evs[evs.len() - 1];
        out.push(RawProblemEvent {
            fingerprint: "pat:hook_denial_storm".to_string(),
            title: "Pre-tool hook denial storm in session".to_string(),
            category: "hook_denial_storm".to_string(),
            kind: ProblemKind::SilentPattern,
            occurrence: ProblemOccurrence {
                timestamp_ms: last.timestamp_ms,
                project_root: last.project_root.clone(),
                project_name: last.project_name.clone(),
                file_path: if last.target.is_empty() { "<hook>".into() } else { last.target.clone() },
                operation: "hook_blocked".to_string(),
                surface: last.surface.clone(),
                agent: last.agent.clone(),
                aice_version: last_ver.map(str::to_string),
                wasted_tokens: 0,
                extra_turns: 0,
                message: format!(
                    "{} consecutive hook_blocked denials within 10m window (last tool='{}' reason='{}')",
                    evs.len(), last.tool, last.reason
                ),
                turn_replay: Vec::new(),
            },
        });
    }
    out
}

pub(crate) fn detect_disabled_project_errors(errors: &[TelemetryErrorEvent]) -> Vec<RawProblemEvent> {
    let mut out = Vec::new();
    for err in errors {
        if err.error_message.to_ascii_lowercase().contains("aice is disabled for this project") {
            let project_name = if err.project_name.is_empty() { "root".into() } else { err.project_name.clone() };
            let wasted = sanitize_error_wasted_tokens(&err.operation, err.wasted_input_tokens);
            out.push(RawProblemEvent {
                fingerprint: "pat:disabled_project_turn1_trap".to_string(),
                title: "Turn-1 aice_read/aice_splice rejected on disabled project".to_string(),
                category: "disabled_project_turn1_trap".to_string(),
                kind: ProblemKind::SilentPattern,
                occurrence: ProblemOccurrence {
                    timestamp_ms: err.timestamp_ms,
                    project_root: err.project_root.clone(),
                    project_name,
                    file_path: err.file_path.clone(),
                    operation: err.operation.clone(),
                    surface: err.surface.clone(),
                    agent: err.agent.clone(),
                    aice_version: err.aice_version.clone(),
                    wasted_tokens: wasted,
                    extra_turns: 0,
                    message: err.error_message.clone(),
                    turn_replay: Vec::new(),
                },
            });
        }
    }
    out
}
