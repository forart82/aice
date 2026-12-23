use std::fmt::Write as _;

use aice_governance::escape_json_str;

use crate::logs_types::{
    CompleteLogItem, CompleteLogMetrics, CompleteLogResponse, EphemeralExcludedCounts,
    LogExportFormat, StreamCounts,
};
use crate::problems_json::push_str_array;
use crate::problems_types::TurnReplayStep;

fn push_opt_str(v: Option<&str>, out: &mut String) {
    match v {
        Some(s) => escape_json_str(s, out),
        None => out.push_str("null"),
    }
}

fn push_opt_usize(v: Option<usize>, out: &mut String) {
    match v {
        Some(n) => { let _ = write!(out, "{n}"); }
        None => out.push_str("null"),
    }
}

fn push_opt_isize(v: Option<isize>, out: &mut String) {
    match v {
        Some(n) => { let _ = write!(out, "{n}"); }
        None => out.push_str("null"),
    }
}

fn push_opt_bool(v: Option<bool>, out: &mut String) {
    match v {
        Some(b) => out.push_str(if b { "true" } else { "false" }),
        None => out.push_str("null"),
    }
}

pub(crate) fn write_stream_counts_json(c: &StreamCounts, out: &mut String) {
    let _ = write!(
        out,
        "{{\"all\":{},\"errors\":{},\"benignErrors\":{},\"silent\":{},\"problems\":{},\"gains\":{},\"routing\":{},\"manual\":{}}}",
        c.all, c.errors, c.benign_errors, c.silent, c.problems, c.gains, c.routing, c.manual
    );
}

pub(crate) fn write_ephemeral_excluded_json(e: &EphemeralExcludedCounts, out: &mut String) {
    let _ = write!(
        out,
        "{{\"total\":{},\"errors\":{},\"silent\":{},\"gains\":{},\"routing\":{},\"manual\":{},\"projects\":{},\"transcripts\":{}}}",
        e.total, e.errors, e.silent, e.gains, e.routing, e.manual, e.projects, e.transcripts
    );
}

fn write_replay_step_json(st: &TurnReplayStep, out: &mut String) {
    let _ = write!(out, "{{\"turn\":{},\"role\":", st.turn);
    escape_json_str(&st.role, out);
    out.push_str(",\"tool\":");
    escape_json_str(&st.tool, out);
    out.push_str(",\"summary\":");
    escape_json_str(&st.summary, out);
    let _ = write!(
        out,
        ",\"bytes\":{},\"inputTokens\":{},\"cacheReadTokens\":{},\"outputTokens\":{}}}",
        st.bytes, st.input_tokens, st.cache_read_tokens, st.output_tokens
    );
}

fn write_metrics_json(m: &CompleteLogMetrics, out: &mut String) {
    out.push_str("{\"wastedTokens\":"); push_opt_usize(m.wasted_tokens, out);
    out.push_str(",\"extraTurns\":"); push_opt_usize(m.extra_turns, out);
    out.push_str(",\"nativeChars\":"); push_opt_usize(m.native_chars, out);
    out.push_str(",\"aiceChars\":"); push_opt_usize(m.aice_chars, out);
    out.push_str(",\"nativeCl100k\":"); push_opt_usize(m.native_cl100k, out);
    out.push_str(",\"aiceCl100k\":"); push_opt_usize(m.aice_cl100k, out);
    out.push_str(",\"realisticNativeCl100k\":"); push_opt_usize(m.realistic_native_cl100k, out);
    out.push_str(",\"realisticSavedCl100k\":"); push_opt_isize(m.realistic_saved_cl100k, out);
    out.push_str(",\"hookRouted\":"); push_opt_bool(m.hook_routed, out);
    out.push_str(",\"voluntary\":"); push_opt_bool(m.voluntary, out);
    out.push_str(",\"isExpectedBypass\":"); push_opt_bool(m.is_expected_bypass, out);
    out.push_str(",\"routingAction\":"); push_opt_str(m.routing_action.as_deref(), out);
    out.push_str(",\"routingReason\":"); push_opt_str(m.routing_reason.as_deref(), out);
    out.push_str(",\"tool\":"); push_opt_str(m.tool.as_deref(), out);
    out.push_str(",\"language\":"); push_opt_str(m.language.as_deref(), out);
    out.push_str(",\"isWrite\":"); push_opt_bool(m.is_write, out);
    out.push_str(",\"isSearchMode\":"); push_opt_bool(m.is_search_mode, out);
    out.push_str(",\"isTruncated\":"); push_opt_bool(m.is_truncated, out);
    out.push_str(",\"readFlags\":"); push_str_array(&m.read_flags, out);
    out.push_str(",\"multiFiles\":"); push_str_array(&m.multi_files, out);
    out.push_str(",\"contentHash\":"); push_opt_str(m.content_hash.as_deref(), out);
    out.push('}');
}

pub(crate) fn write_complete_log_item_json(item: &CompleteLogItem, out: &mut String) {
    out.push_str("{\"logId\":"); escape_json_str(&item.log_id, out);
    out.push_str(",\"stream\":"); escape_json_str(item.stream, out);
    let _ = write!(out, ",\"timestampMs\":{},\"projectRoot\":", item.timestamp_ms);
    escape_json_str(&item.project_root, out);
    out.push_str(",\"projectName\":"); escape_json_str(&item.project_name, out);
    out.push_str(",\"rawProjectRoot\":"); escape_json_str(&item.raw_project_root, out);
    let _ = write!(out, ",\"isEphemeral\":{},\"surface\":", item.is_ephemeral);
    escape_json_str(&item.surface, out);
    out.push_str(",\"agent\":"); escape_json_str(&item.agent, out);
    out.push_str(",\"operation\":"); escape_json_str(&item.operation, out);
    out.push_str(",\"filePath\":"); escape_json_str(&item.file_path, out);
    out.push_str(",\"aiceVersion\":"); push_opt_str(item.aice_version.as_deref(), out);
    out.push_str(",\"outcome\":"); escape_json_str(&item.outcome, out);
    let _ = write!(out, ",\"benign\":{},\"problemId\":", item.benign);
    push_opt_str(item.problem_id.as_deref(), out);
    out.push_str(",\"problemStatus\":"); push_opt_str(item.problem_status.as_deref(), out);
    out.push_str(",\"fingerprint\":"); push_opt_str(item.fingerprint.as_deref(), out);
    out.push_str(",\"category\":"); escape_json_str(&item.category, out);
    out.push_str(",\"title\":"); escape_json_str(&item.title, out);
    out.push_str(",\"message\":"); escape_json_str(&item.message, out);
    let _ = write!(out, ",\"legacyTruncated\":{},\"metrics\":", item.legacy_truncated);
    write_metrics_json(&item.metrics, out);
    out.push_str(",\"turnReplay\":[");
    for (i, st) in item.turn_replay.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_replay_step_json(st, out);
    }
    out.push_str("]}");
}

pub fn complete_logs_to_json(resp: &CompleteLogResponse) -> String {
    let mut out = String::with_capacity(resp.items.len() * 512 + 1024);
    let _ = write!(
        out,
        "{{\"offset\":{},\"limit\":{},\"totalMatched\":{},\"hasMore\":{},\"sort\":",
        resp.offset, resp.limit, resp.total_matched, resp.has_more
    );
    escape_json_str(resp.sort.as_str(), &mut out);
    out.push_str(",\"stream\":");
    escape_json_str(resp.stream.as_str(), &mut out);
    let _ = write!(out, ",\"hideEphemeral\":{},\"streamCounts\":", resp.hide_ephemeral);
    write_stream_counts_json(&resp.stream_counts, &mut out);
    out.push_str(",\"ephemeralExcluded\":");
    write_ephemeral_excluded_json(&resp.ephemeral_excluded, &mut out);
    out.push_str(",\"facets\":{\"surfaces\":");
    push_str_array(&resp.facets.surfaces, &mut out);
    out.push_str(",\"operations\":");
    push_str_array(&resp.facets.operations, &mut out);
    out.push_str(",\"categories\":");
    push_str_array(&resp.facets.categories, &mut out);
    out.push_str(",\"agents\":");
    push_str_array(&resp.facets.agents, &mut out);
    out.push_str(",\"versions\":");
    push_str_array(&resp.facets.versions, &mut out);
    out.push_str("},\"historyCoverage\":");
    crate::system_health::write_history_coverage_json(&resp.history_coverage, &mut out);
    out.push_str(",\"items\":[");
    for (i, item) in resp.items.iter().enumerate() {
        if i > 0 { out.push(','); }
        write_complete_log_item_json(item, &mut out);
    }
    out.push_str("]}");
    out
}

/// Neutralizes CSV formula injection (`=`, `+`, `-`, `@`, `\t`, `\r` prefix) on text columns
/// and applies standard RFC-4180 quoting.
pub(crate) fn csv_escape_text(raw: &str, out: &mut String) {
    let needs_prefix = raw
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'));
    let needs_quote = needs_prefix
        || raw.contains([',', '"', '\n', '\r']);
    if !needs_quote {
        out.push_str(raw);
        return;
    }
    out.push('"');
    if needs_prefix {
        out.push('\'');
    }
    for ch in raw.chars() {
        if ch == '"' {
            out.push_str("\"\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
}

pub(crate) fn format_logs_export(items: &[CompleteLogItem], format: LogExportFormat) -> String {
    match format {
        LogExportFormat::Ndjson => {
            let mut out = String::with_capacity(items.len() * 480);
            for item in items {
                write_complete_log_item_json(item, &mut out);
                out.push('\n');
            }
            out
        }
        LogExportFormat::Json => {
            let mut out = String::with_capacity(items.len() * 480 + 2);
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 { out.push(','); }
                write_complete_log_item_json(item, &mut out);
            }
            out.push(']');
            out
        }
        LogExportFormat::Csv => {
            let mut out = String::with_capacity(items.len() * 256 + 256);
            out.push_str("logId,stream,timestampMs,projectRoot,projectName,isEphemeral,surface,agent,operation,filePath,aiceVersion,outcome,benign,legacyTruncated,problemId,problemStatus,fingerprint,category,title,wastedTokens,extraTurns,nativeCl100k,aiceCl100k,realisticSavedCl100k,message\n");
            for item in items {
                csv_escape_text(&item.log_id, &mut out); out.push(',');
                csv_escape_text(item.stream, &mut out); out.push(',');
                let _ = write!(out, "{},", item.timestamp_ms);
                csv_escape_text(&item.project_root, &mut out); out.push(',');
                csv_escape_text(&item.project_name, &mut out); out.push(',');
                let _ = write!(out, "{},", item.is_ephemeral);
                csv_escape_text(&item.surface, &mut out); out.push(',');
                csv_escape_text(&item.agent, &mut out); out.push(',');
                csv_escape_text(&item.operation, &mut out); out.push(',');
                csv_escape_text(&item.file_path, &mut out); out.push(',');
                csv_escape_text(item.aice_version.as_deref().unwrap_or(""), &mut out); out.push(',');
                csv_escape_text(&item.outcome, &mut out); out.push(',');
                let _ = write!(out, "{},{},", item.benign, item.legacy_truncated);
                csv_escape_text(item.problem_id.as_deref().unwrap_or(""), &mut out); out.push(',');
                csv_escape_text(item.problem_status.as_deref().unwrap_or(""), &mut out); out.push(',');
                csv_escape_text(item.fingerprint.as_deref().unwrap_or(""), &mut out); out.push(',');
                csv_escape_text(&item.category, &mut out); out.push(',');
                csv_escape_text(&item.title, &mut out); out.push(',');
                if let Some(w) = item.metrics.wasted_tokens { let _ = write!(out, "{w}"); } out.push(',');
                if let Some(et) = item.metrics.extra_turns { let _ = write!(out, "{et}"); } out.push(',');
                if let Some(n1) = item.metrics.native_cl100k { let _ = write!(out, "{n1}"); } out.push(',');
                if let Some(a1) = item.metrics.aice_cl100k { let _ = write!(out, "{a1}"); } out.push(',');
                if let Some(rs) = item.metrics.realistic_saved_cl100k { let _ = write!(out, "{rs}"); } out.push(',');
                csv_escape_text(&item.message, &mut out);
                out.push('\n');
            }
            out
        }
    }
}
