use std::collections::BTreeSet;

use crate::economics_reconcile::{PARALLEL_SLICE_GAP_MS, ReconciledFailure};
use crate::record::{CanonicalTelemetryCommand, TelemetryEvent};

const LARGE_OUTLINE_MIN_TOKENS: usize = 1_500;
const PARTIAL_BATCH_WINDOW_MS: u64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TurnEconomicsSummary {
    pub(crate) eliminated_followup_read_turns: usize,
    pub(crate) partial_commit_turns_saved: usize,
    pub(crate) inline_context_turns_saved: usize,
    pub(crate) estimated_turns_saved: isize,
    pub(crate) single_call_token_overhead_cl100k: usize,
    pub(crate) turn_efficiency_verdict: &'static str,
}

fn concrete_event_files<'a>(ev: &'a TelemetryEvent) -> Vec<&'a str> {
    let mut seen: BTreeSet<&'a str> = BTreeSet::new();
    let mut out: Vec<&'a str> = Vec::new();
    let mut push_if_concrete = |raw: &'a str| {
        if !raw.is_empty() && (!raw.starts_with('<') || raw == "<stdin>") && seen.insert(raw) {
            out.push(raw);
        }
    };
    for f in &ev.multi_files {
        push_if_concrete(f.as_str());
    }
    if ev.file_path != "<multi-context>" {
        push_if_concrete(ev.file_path.as_str());
    }
    out
}

pub(crate) fn compute_turn_economics(
    sorted: &[&TelemetryEvent],
    failures: &[ReconciledFailure],
    sequential_pagination_turns: usize,
    healthy_splice: bool,
) -> TurnEconomicsSummary {
    let mut eliminated_followup_read_turns = 0usize;
    let mut inline_context_turns_saved = 0usize;
    let mut single_call_token_overhead_cl100k = 0usize;

    let mut large_outline_files: BTreeSet<&str> = BTreeSet::new();
    let mut searched_files: BTreeSet<&str> = BTreeSet::new();
    let mut read_files: BTreeSet<&str> = BTreeSet::new();
    let mut last_direct_write_ts: Option<u64> = None;
    let mut committed_writes: Vec<(u64, &str)> = Vec::new();

    for ev in sorted {
        if ev.is_cli_error() {
            continue;
        }
        let rnat = ev.realistic_native();
        let raice = ev.realistic_aice();
        if raice > rnat {
            single_call_token_overhead_cl100k =
                single_call_token_overhead_cl100k.saturating_add(raice - rnat);
        }

        let concrete = concrete_event_files(ev);
        if ev.is_write {
            committed_writes.push((ev.timestamp_ms, ev.surface.as_str()));
            if ev.operation != "create" {
                let mut matched_searched = false;
                for f in &concrete {
                    if searched_files.remove(f) {
                        matched_searched = true;
                    }
                }
                if matched_searched {
                    let same_write_turn = last_direct_write_ts.is_some_and(|pts| {
                        ev.timestamp_ms >= pts && ev.timestamp_ms - pts < PARALLEL_SLICE_GAP_MS
                    });
                    if !same_write_turn {
                        inline_context_turns_saved += 1;
                    }
                    last_direct_write_ts = Some(ev.timestamp_ms);
                }
            }
            continue;
        }

        if ev.is_search_mode {
            if ev.aice_cl100k > 0 {
                for f in &concrete {
                    if !read_files.contains(f) {
                        searched_files.insert(f);
                    }
                }
                if concrete.len() >= 2 {
                    inline_context_turns_saved += 1;
                }
            }
            continue;
        }

        let is_auto_outline = rnat == ev.native_cl100k
            && ev.native_cl100k >= LARGE_OUTLINE_MIN_TOKENS
            && ev.aice_cl100k.saturating_mul(100) <= ev.native_cl100k.saturating_mul(40);
        let is_outline = ev.operation == "outline" || is_auto_outline;
        let is_targeted_slice = rnat < ev.native_cl100k;

        for f in &concrete {
            read_files.insert(f);
            searched_files.remove(f);
        }

        if is_outline {
            if ev.native_cl100k >= LARGE_OUTLINE_MIN_TOKENS {
                for f in &concrete {
                    large_outline_files.insert(f);
                }
            }
        } else {
            if ev.file_path == "<multi-context>" && concrete.len() >= 2 {
                eliminated_followup_read_turns += 1;
            }
            if is_targeted_slice && ev.native_cl100k >= LARGE_OUTLINE_MIN_TOKENS {
                let mut credited_outline_slice = false;
                for f in &concrete {
                    if large_outline_files.remove(f) {
                        credited_outline_slice = true;
                    }
                }
                if credited_outline_slice {
                    eliminated_followup_read_turns += 1;
                }
            }
        }
    }

    let mut partial_commit_turns_saved = 0usize;
    let mut last_partial_ts: Option<u64> = None;
    for fail in failures {
        if fail.command != CanonicalTelemetryCommand::SpliceWrite {
            continue;
        }
        let has_co_committed_write = committed_writes.iter().any(|&(wts, wsurf)| {
            let surf_ok = fail.surface.is_empty() || wsurf.is_empty() || fail.surface == wsurf;
            surf_ok && fail.timestamp_ms > 0 && wts > 0 && fail.timestamp_ms.abs_diff(wts) <= PARTIAL_BATCH_WINDOW_MS
        });
        if has_co_committed_write || (fail.is_partial_hint && !committed_writes.is_empty()) {
            let same_partial_batch = last_partial_ts.is_some_and(|pts| {
                fail.timestamp_ms.abs_diff(pts) <= PARTIAL_BATCH_WINDOW_MS
            });
            if !same_partial_batch {
                partial_commit_turns_saved += 1;
                last_partial_ts = Some(fail.timestamp_ms);
            }
        }
    }

    let failed_retry_turns = failures.len();
    let gross_saved = eliminated_followup_read_turns
        .saturating_add(inline_context_turns_saved)
        .saturating_add(partial_commit_turns_saved);
    let gross_lost = sequential_pagination_turns.saturating_add(failed_retry_turns);
    let estimated_turns_saved = gross_saved.min(isize::MAX as usize) as isize
        - gross_lost.min(isize::MAX as usize) as isize;

    let turn_efficiency_verdict = if sorted.is_empty() && failed_retry_turns == 0 {
        "NEUTRAL"
    } else if estimated_turns_saved > 0 {
        if healthy_splice { "TURN-REDUCING" } else { "MIXED" }
    } else if estimated_turns_saved < 0 || failed_retry_turns > 0 {
        "TURN-CONSUMING"
    } else if single_call_token_overhead_cl100k > 0 {
        "TOKEN-OVERHEAD-NO-TURN-GAIN"
    } else {
        "NEUTRAL"
    };

    TurnEconomicsSummary {
        eliminated_followup_read_turns,
        partial_commit_turns_saved,
        inline_context_turns_saved,
        estimated_turns_saved,
        single_call_token_overhead_cl100k,
        turn_efficiency_verdict,
    }
}
