use std::collections::HashMap;
use std::sync::OnceLock;

use aice_governance::MANDATORY_AGENT_RULES_MARKDOWN;

use crate::bpe::count_cl100k;
use crate::economics_rollup::sanitize_error_wasted_tokens;
use crate::error_log::TelemetryErrorEvent;
use crate::record::{CanonicalTelemetryCommand, TelemetryEvent};

pub(crate) const PARALLEL_SLICE_GAP_MS: u64 = 12_000;
const REPEAT_READ_WINDOW_MS: u64 = 90_000;
pub(crate) const HEALTHY_SPLICE_ERR_PCT_MAX: f64 = 5.0;

/// Canonical Rule 01 billable quota weights (parity-locked with `benchmarks/runner/config.py`).
pub const QUOTA_W_UNCACHED_IN: f64 = 1.0;
pub const QUOTA_W_CACHE_READ: f64 = 0.1;
pub const QUOTA_W_OUTPUT: f64 = 4.0;

/// Compute symmetric billable quota `Q(S) = 1.0*T_uncached_in + 0.1*T_cache_read + 4.0*T_out`,
/// rounded to 2 decimal places (identical to `benchmarks/runner/config.py::compute_billable_quota`).
pub fn compute_billable_quota(uncached_input: usize, cache_read: usize, output: usize) -> f64 {
    let raw = QUOTA_W_UNCACHED_IN * (uncached_input as f64)
        + QUOTA_W_CACHE_READ * (cache_read as f64)
        + QUOTA_W_OUTPUT * (output as f64);
    (raw * 100.0).round() / 100.0
}

pub const CANONICAL_MCP_TOOLS_JSON: &str = r#"[{"description":"Read/outline/search/find (2-4 <8KB or parallel SAME turn).","inputSchema":{"properties":{"glob":{"type":"string"},"lines":{"type":"string"},"path":{"type":"string"},"paths":{"type":"array"},"search":{"type":"string"},"symbol":{"type":"string"}},"required":[],"type":"object"},"name":"aice_read"},{"description":"Edit/create/delete via === file === (2-4/call): <<<>>> hunks,:sym,:eof,:overwrite.","inputSchema":{"properties":{"code":{"type":"string"},"delete":{"type":"boolean"},"diff":{"type":"boolean"},"dryRun":{"type":"boolean"},"filePath":{"type":"string"},"symbol":{"type":"string"}},"required":[],"type":"object"},"name":"aice_splice"}]"#;

static RULE_BUDGET_CACHE: OnceLock<usize> = OnceLock::new();
static MCP_BUDGET_CACHE: OnceLock<usize> = OnceLock::new();

pub(crate) fn rule_overhead_budget_cl100k() -> usize {
    *RULE_BUDGET_CACHE.get_or_init(|| count_cl100k(MANDATORY_AGENT_RULES_MARKDOWN))
}

pub fn mcp_schema_budget_cl100k() -> usize {
    *MCP_BUDGET_CACHE.get_or_init(|| count_cl100k(CANONICAL_MCP_TOOLS_JSON))
}

pub(crate) fn calc_pct(saved: isize, native: usize) -> f64 {
    if native == 0 {
        return 0.0;
    }
    ((saved as f64 / native as f64) * 1000.0).round() / 10.0
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandHonestBucket {
    pub command: CanonicalTelemetryCommand,
    pub calls: usize,
    pub win_calls: usize,
    pub loss_calls: usize,
    pub win_pct: f64,
    pub error_calls: usize,
    pub err_pct: f64,
    pub realistic_native_cl100k: usize,
    pub aice_cl100k: usize,
    pub net_delta_cl100k: isize,
    pub delta_pct: f64,
    pub raw_native_ref_cl100k: usize,
}

pub(crate) struct RuleBreakEvenMetrics {
    pub(crate) rule_budget_cl100k: usize,
    pub(crate) net_after_rule_budget_cl100k: isize,
    pub(crate) rule_break_even_multiple: f64,
    pub(crate) rule_break_even_reached: bool,
}

/// Computes honest rule break-even against the actual session-gap `rule_replay_tax_cl100k`
/// rather than a one-time single-card constant.
pub(crate) fn compute_rule_break_even_metrics(
    saved_tokens_cl100k: isize,
    rule_replay_tax_cl100k: usize,
) -> RuleBreakEvenMetrics {
    let card_budget = rule_overhead_budget_cl100k();
    let denom = if rule_replay_tax_cl100k > 0 {
        rule_replay_tax_cl100k
    } else {
        card_budget
    };
    let mult = if denom > 0 {
        ((saved_tokens_cl100k as f64 / denom as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };
    RuleBreakEvenMetrics {
        rule_budget_cl100k: card_budget,
        net_after_rule_budget_cl100k: saved_tokens_cl100k - rule_replay_tax_cl100k as isize,
        rule_break_even_multiple: mult,
        rule_break_even_reached: rule_replay_tax_cl100k > 0
            && saved_tokens_cl100k >= rule_replay_tax_cl100k as isize,
    }
}

/// Tracks genuine repeat reads: ONLY flags when the same `(project, file_path)` is re-read
/// with identical `(operation, realistic_native, aice_cl100k)` within 90s and no intervening write.
#[derive(Default)]
pub(crate) struct RepeatReadTracker {
    last_by_proj_file: HashMap<(String, String), (u64, String, usize, usize)>,
}

impl RepeatReadTracker {
    pub(crate) fn check_and_advance_in_root(&mut self, root: &str, ev: &TelemetryEvent) -> bool {
        if ev.is_cli_error() {
            return false;
        }
        let files: Vec<String> = if !ev.file_path.starts_with('<') {
            vec![ev.file_path.clone()]
        } else if ev.file_path == "<multi-context>" {
            ev.multi_files.iter().filter(|f| !f.starts_with('<')).cloned().collect()
        } else {
            Vec::new()
        };
        if files.is_empty() {
            return false;
        }
        if ev.is_write {
            for f in files {
                self.last_by_proj_file.remove(&(root.to_string(), f));
            }
            return false;
        }
        let rn = ev.realistic_native();
        let a1 = ev.aice_cl100k;
        let mut repeat = false;
        for f in files {
            let key = (root.to_string(), f);
            if let Some((prev_ts, prev_op, prev_rn, prev_a1)) = self.last_by_proj_file.get(&key)
                && ev.timestamp_ms >= *prev_ts
                && ev.timestamp_ms - *prev_ts < REPEAT_READ_WINDOW_MS
                && *prev_op == ev.operation
                && *prev_rn == rn
                && *prev_a1 == a1
            {
                repeat = true;
            }
            self.last_by_proj_file
                .insert(key, (ev.timestamp_ms, ev.operation.clone(), rn, a1));
        }
        repeat
    }
}

pub(crate) struct ReconciledFailure {
    pub(crate) command: CanonicalTelemetryCommand,
    pub(crate) aice_tokens: usize,
    pub(crate) wasted_input: Option<usize>,
    pub(crate) timestamp_ms: u64,
    pub(crate) surface: String,
    pub(crate) is_partial_hint: bool,
}

pub(crate) fn is_non_telemetry_command_error(err: &TelemetryErrorEvent) -> bool {
    let op = err.operation.trim().to_ascii_lowercase();
    matches!(
        op.as_str(),
        "verify" | "admin" | "doctor" | "agents" | "enable" | "disable" | "config" | "gain" | "analyze" | "mcp"
    ) || (op == "context" && err.file_path == "<verify>")
}

pub(crate) fn classify_error_command(err: &TelemetryErrorEvent) -> CanonicalTelemetryCommand {
    let lower = err.error_message.to_ascii_lowercase();
    if lower.contains("aice find") || lower.contains("aice tree") {
        CanonicalTelemetryCommand::Find
    } else if lower.contains("aice search")
        || lower.contains("aice grep")
        || lower.contains("--search")
    {
        CanonicalTelemetryCommand::Search
    } else if matches!(err.operation.as_str(), "splice" | "create" | "patch") {
        CanonicalTelemetryCommand::SpliceWrite
    } else if err.operation == "outline" {
        CanonicalTelemetryCommand::Outline
    } else {
        CanonicalTelemetryCommand::Read
    }
}

pub(crate) fn reconcile_failures<'a>(
    sorted: &[&TelemetryEvent],
    errs: &[&'a TelemetryErrorEvent],
) -> (Vec<ReconciledFailure>, Vec<&'a TelemetryErrorEvent>) {
    let mut used = vec![false; errs.len()];
    let mut failures = Vec::new();
    for ev in sorted.iter().filter(|e| e.is_cli_error()) {
        if matches!(ev.operation.as_str(), "verify" | "admin") {
            continue;
        }
        let mut matched = None;
        for (i, err) in errs.iter().enumerate() {
            if !used[i]
                && (ev.surface.is_empty() || err.surface.is_empty() || err.surface == ev.surface)
                && err.operation == ev.operation
                && (ev.timestamp_ms == 0
                    || err.timestamp_ms == 0
                    || ev.timestamp_ms.abs_diff(err.timestamp_ms) <= 5_000)
            {
                matched = Some(i);
                break;
            }
        }
        let mut wasted = match sanitize_error_wasted_tokens(&ev.operation, ev.wasted_input_tokens) {
            0 => None,
            w => Some(w),
        };
        let mut cmd = ev.classify_command();
        let mut is_partial_hint = false;
        if let Some(idx) = matched {
            used[idx] = true;
            is_partial_hint = errs[idx].error_message.contains("PARTIAL");
            let ew = sanitize_error_wasted_tokens(&errs[idx].operation, errs[idx].wasted_input_tokens);
            if ew > 0 && wasted.is_none_or(|w| ew > w) {
                wasted = Some(ew);
            }
            if cmd == CanonicalTelemetryCommand::Read {
                let inferred = classify_error_command(errs[idx]);
                if inferred != CanonicalTelemetryCommand::Read {
                    cmd = inferred;
                }
            }
        }
        failures.push(ReconciledFailure {
            command: cmd,
            aice_tokens: ev.aice_cl100k,
            wasted_input: wasted,
            timestamp_ms: ev.timestamp_ms,
            surface: ev.surface.clone(),
            is_partial_hint,
        });
    }
    let mut unmatched = Vec::new();
    for (i, err) in errs.iter().enumerate() {
        if !used[i] && !is_non_telemetry_command_error(err) {
            unmatched.push(*err);
            let sw = sanitize_error_wasted_tokens(&err.operation, err.wasted_input_tokens);
            failures.push(ReconciledFailure {
                command: classify_error_command(err),
                aice_tokens: 0,
                wasted_input: (sw > 0).then_some(sw),
                timestamp_ms: err.timestamp_ms,
                surface: err.surface.clone(),
                is_partial_hint: err.error_message.contains("PARTIAL"),
            });
        }
    }
    (failures, unmatched)
}

pub(crate) fn empty_cmd_bucket(command: CanonicalTelemetryCommand) -> CommandHonestBucket {
    CommandHonestBucket {
        command,
        calls: 0,
        win_calls: 0,
        loss_calls: 0,
        win_pct: 0.0,
        error_calls: 0,
        err_pct: 0.0,
        realistic_native_cl100k: 0,
        aice_cl100k: 0,
        net_delta_cl100k: 0,
        delta_pct: 0.0,
        raw_native_ref_cl100k: 0,
    }
}

pub(crate) fn finalize_cmd_bucket(mut b: CommandHonestBucket) -> CommandHonestBucket {
    b.net_delta_cl100k = b.realistic_native_cl100k as isize - b.aice_cl100k as isize;
    b.delta_pct = calc_pct(b.net_delta_cl100k, b.realistic_native_cl100k);
    b.win_pct = calc_pct(b.win_calls as isize, b.calls);
    b.err_pct = calc_pct(b.error_calls as isize, b.calls);
    b
}
