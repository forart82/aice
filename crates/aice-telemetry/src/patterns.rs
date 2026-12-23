use std::collections::BTreeMap;

use crate::economics_dist::is_ranged_sliced_read;
use crate::economics_rollup::sanitize_error_wasted_tokens;
use crate::error_log::{TelemetryErrorEvent, is_benign_non_error_message};
use crate::error_norm::{category_slug, fingerprint_error};
use crate::problems_types::{ProblemKind, ProblemOccurrence};
use crate::project_rollup::is_non_code_or_binary_path;
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;

pub(crate) const MCP_SPILL_BYTE_LIMIT: usize = 8_800;
pub(crate) const CLI_SPILL_BYTE_LIMIT: usize = 8_800;
const CHUNK_SPLIT_WINDOW_MS: u64 = 12_000;
const CHUNK_SPLIT_MIN_GAP_MS: u64 = 1_500;
const CHUNK_SPLIT_MIN_WASTED: usize = 50;
const POST_SPLICE_WINDOW_MS: u64 = 15_000;
const MIN_BLOAT_TOKENS: usize = 50;

#[derive(Debug, Clone)]
pub(crate) struct RawProblemEvent {
    pub fingerprint: String,
    pub title: String,
    pub category: String,
    pub kind: ProblemKind,
    pub occurrence: ProblemOccurrence,
}

pub(crate) fn is_sentinel_path(path: &str) -> bool {
    let t = path.trim();
    t.is_empty() || (t.starts_with('<') && t.ends_with('>'))
}

pub(crate) fn is_intentional_fallback_reason(reason: &str) -> bool {
    let r = reason.trim().to_ascii_lowercase();
    r.is_empty()
        || matches!(
            r.as_str(),
            "disabled_project" | "multimodal_or_binary" | "external_path" | "cross_repo_read"
                | "subagent_no_aice" | "exempt_aice_file" | "shell_read_passthrough" | "no_target"
                | "binary_file" | "unsupported_extension" | "non_file_command"
        )
}

fn is_heredoc_token_target(target: &str) -> bool {
    let t = target.trim().trim_matches(['\'', '"']);
    t.starts_with('<') && !t.ends_with('>')
}

pub(crate) fn detect_error_events(errors: &[TelemetryErrorEvent]) -> Vec<RawProblemEvent> {
    let mut out = Vec::with_capacity(errors.len());
    for err in errors {
        if is_benign_non_error_message(&err.error_message)
            || err.error_message.to_ascii_lowercase().contains("aice is disabled for this project")
        {
            continue;
        }
        let (fp, category, title) = fingerprint_error(&err.operation, &err.error_message);
        let project_name = if err.project_name.is_empty() { "root".to_string() } else { err.project_name.clone() };
        let wasted = sanitize_error_wasted_tokens(&err.operation, err.wasted_input_tokens);
        out.push(RawProblemEvent {
            fingerprint: fp,
            title,
            category,
            kind: ProblemKind::Error,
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
    out.extend(crate::patterns_extra::detect_disabled_project_errors(errors));
    out
}

pub(crate) fn detect_gain_patterns(events: &[TelemetryEvent]) -> Vec<RawProblemEvent> {
    let mut out = Vec::new();
    let mut by_file_hash: BTreeMap<(&str, &str, &str), Vec<&TelemetryEvent>> = BTreeMap::new();
    let mut by_proj_file: BTreeMap<(&str, &str), Vec<&TelemetryEvent>> = BTreeMap::new();

    for ev in events {
        if ev.is_cli_error() {
            continue;
        }
        // 1. MCP output spill (> 8,800 chars on MCP read surface; never flag writes; 0 fabricated waste/turns)
        if !ev.is_write && ev.surface == "mcp" && ev.aice_chars > MCP_SPILL_BYTE_LIMIT {
            let op = ev.operation.as_str();
            out.push(RawProblemEvent {
                fingerprint: format!("pat:mcp_output_spill:{op}"),
                title: format!("MCP output spill > 8.8KB ({op})"),
                category: "mcp_output_spill".to_string(),
                kind: ProblemKind::SilentPattern,
                occurrence: gain_occ(
                    ev,
                    0,
                    0,
                    format!("MCP {op} emitted {} chars ({} tok) exceeding 8,800 B cap on {}", ev.aice_chars, ev.aice_cl100k, ev.file_path),
                ),
            });
        }

        // 2. Silent token bloat (exclude search mode & sentinel paths)
        if !ev.is_write
            && !ev.is_search_mode
            && !is_sentinel_path(&ev.file_path)
            && matches!(ev.operation.as_str(), "read" | "context" | "outline")
            && ev.language != "Verify"
            && ev.native_cl100k > 0
        {
            let raw_bloat = ev.aice_cl100k.saturating_sub(ev.native_cl100k);
            let raw_thresh = MIN_BLOAT_TOKENS.max(ev.native_cl100k / 20);
            let rn = ev.realistic_native();
            let rs = ev.realistic_saved();
            let real_bloat = (rs < 0 && rn > 0 && ev.aice_cl100k > rn)
                .then(|| (-rs).max(0) as usize)
                .filter(|&b| b > MIN_BLOAT_TOKENS.max(rn / 20));
            if raw_bloat > raw_thresh || (ev.aice_cl100k >= ev.native_cl100k && real_bloat.is_some()) {
                let wasted = raw_bloat.max(real_bloat.unwrap_or(0));
                out.push(RawProblemEvent {
                    fingerprint: format!("pat:silent_token_bloat:{}", ev.operation),
                    title: format!("Silent token bloat on {} (AICE > native)", ev.operation),
                    category: "silent_token_bloat".to_string(),
                    kind: ProblemKind::SilentPattern,
                    occurrence: gain_occ(
                        ev,
                        wasted,
                        0,
                        format!("{} on {} emitted {} tok vs native {} tok (realistic delta {}t)", ev.operation, ev.file_path, ev.aice_cl100k, ev.native_cl100k, rs),
                    ),
                });
            }
        }

        if !is_sentinel_path(&ev.file_path) {
            if !ev.is_write && !ev.content_hash.is_empty() && ev.native_chars > 0 {
                by_file_hash.entry((&ev.project_root, &ev.file_path, &ev.content_hash)).or_default().push(ev);
            }
            if ev.language != "Verify" && !is_non_code_or_binary_path(&ev.file_path) {
                by_proj_file.entry((&ev.project_root, &ev.file_path)).or_default().push(ev);
            }
        }
    }

    // 3. Chunked full-file split (sequential inter-read gap >= 1.5s, < 12s, sum(ac) >= nc, wasted >= 50, extra_turns = 0)
    for mut group in by_file_hash.into_values() {
        if group.len() < 2 { continue; }
        group.sort_by_key(|e| e.timestamp_ms);
        let mut i = 0;
        while i < group.len() {
            let start = group[i];
            let (mut sum_ac, mut sum_a1, mut j) = (start.aice_chars, start.aice_cl100k, i + 1);
            let mut max_step_gap = 0u64;
            while j < group.len() && group[j].timestamp_ms.saturating_sub(start.timestamp_ms) < CHUNK_SPLIT_WINDOW_MS {
                let step_gap = group[j].timestamp_ms.saturating_sub(group[j - 1].timestamp_ms);
                max_step_gap = max_step_gap.max(step_gap);
                sum_ac = sum_ac.saturating_add(group[j].aice_chars);
                sum_a1 = sum_a1.saturating_add(group[j].aice_cl100k);
                j += 1;
            }
            let burst_len = j - i;
            let span_ms = group[j - 1].timestamp_ms.saturating_sub(start.timestamp_ms);
            let wasted = sum_a1.saturating_sub(start.native_cl100k);
            let cap_forced = group[i..j].iter().any(|e| e.read_flags.iter().any(|f| f == "truncated" || f == "compacted"));
            if !cap_forced && burst_len >= 2
                && (max_step_gap >= CHUNK_SPLIT_MIN_GAP_MS || span_ms >= CHUNK_SPLIT_MIN_GAP_MS)
                && sum_ac >= start.native_chars && wasted >= CHUNK_SPLIT_MIN_WASTED
            {
                out.push(RawProblemEvent {
                    fingerprint: "pat:chunked_full_file_split".to_string(),
                    title: "Chunked full-file split read (<12s)".to_string(),
                    category: "chunked_full_file_split".to_string(),
                    kind: ProblemKind::SilentPattern,
                    occurrence: gain_occ(
                        group[j - 1],
                        wasted,
                        0,
                        format!("{burst_len} reads of {} within {}ms totaling {sum_ac} chars (>= native {} chars, +{wasted}t excess)", start.file_path, span_ms, start.native_chars),
                    ),
                });
                i = j;
            } else {
                i += 1;
            }
        }
    }

    // 4. Post-splice immediate re-read/re-splice (code files only, <= 15s, extra_turns = 0, wasted_tokens = 0)
    for mut seq in by_proj_file.into_values() {
        if seq.len() < 2 { continue; }
        seq.sort_by_key(|e| e.timestamp_ms);
        for w in seq.windows(2) {
            let (prev, next) = (w[0], w[1]);
            if prev.is_write
                && next.timestamp_ms >= prev.timestamp_ms
                && next.timestamp_ms.saturating_sub(prev.timestamp_ms) <= POST_SPLICE_WINDOW_MS
                && next.language != "Verify"
                && next.operation != "verify"
                && (next.is_write || !is_ranged_sliced_read(next))
            {
                let action = if next.is_write { "re-splice" } else { "re-read" };
                out.push(RawProblemEvent {
                    fingerprint: format!("pat:post_splice_{action}"),
                    title: format!("Immediate post-splice {action} (no verify)"),
                    category: "post_splice_reread_or_resplice".to_string(),
                    kind: ProblemKind::SilentPattern,
                    occurrence: gain_occ(
                        next,
                        0,
                        0,
                        format!("{} on {} {}s after successful {}", action, next.file_path, next.timestamp_ms.saturating_sub(prev.timestamp_ms) / 1000, prev.operation),
                    ),
                });
            }
        }
    }

    out.extend(crate::patterns_extra::detect_extra_gain_patterns(events));
    out
}

type VersionedRoutingRef<'a> = (&'a RoutingEvent, Option<&'a str>);

pub(crate) fn detect_routing_fallback_spikes(
    routing: &[RoutingEvent],
    versions: &[Option<String>],
) -> Vec<RawProblemEvent> {
    let mut grouped: BTreeMap<(String, String), Vec<VersionedRoutingRef<'_>>> = BTreeMap::new();
    for (idx, rev) in routing.iter().enumerate() {
        if rev.routing != "fallback"
            || is_intentional_fallback_reason(&rev.reason)
            || is_heredoc_token_target(&rev.target)
        {
            continue;
        }
        let reason = rev.reason.trim().to_ascii_lowercase();
        let ver = versions.get(idx).and_then(|v| v.as_deref());
        grouped.entry((rev.project_root.clone(), reason)).or_default().push((rev, ver));
    }
    let mut out = Vec::new();
    for ((_proj, reason), events) in grouped {
        if events.len() < 2 { continue; }
        let slug = category_slug(&reason);
        let fp = format!("pat:hook_fallback_spike:{slug}");
        for (rev, ver) in events {
            out.push(RawProblemEvent {
                fingerprint: fp.clone(),
                title: format!("Hook fallback spike: {reason}"),
                category: "hook_fallback_spike".to_string(),
                kind: ProblemKind::SilentPattern,
                occurrence: ProblemOccurrence {
                    timestamp_ms: rev.timestamp_ms,
                    project_root: rev.project_root.clone(),
                    project_name: rev.project_name.clone(),
                    file_path: if rev.target.is_empty() { "<hook>".to_string() } else { rev.target.clone() },
                    operation: if rev.tool.is_empty() { "hook".to_string() } else { rev.tool.clone() },
                    surface: rev.surface.clone(),
                    agent: rev.agent.clone(),
                    aice_version: ver.map(str::to_string),
                    wasted_tokens: 0,
                    extra_turns: 0,
                    message: format!("Hook fallback reason='{reason}' tool='{}' target='{}'", rev.tool, rev.target),
                    turn_replay: Vec::new(),
                },
            });
        }
    }
    out.extend(crate::patterns_extra::detect_routing_denial_storms(routing, versions));
    out
}

pub(crate) fn gain_occ(ev: &TelemetryEvent, wasted_tokens: usize, extra_turns: usize, message: String) -> ProblemOccurrence {
    ProblemOccurrence {
        timestamp_ms: ev.timestamp_ms,
        project_root: ev.project_root.clone(),
        project_name: ev.project_name.clone(),
        file_path: ev.file_path.clone(),
        operation: ev.operation.clone(),
        surface: ev.surface.clone(),
        agent: ev.agent.clone(),
        aice_version: ev.aice_version.clone(),
        wasted_tokens,
        extra_turns,
        message,
        turn_replay: Vec::new(),
    }
}
