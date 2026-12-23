use std::collections::{BTreeSet, HashMap};

use crate::logs_filter::{PreparedFilters, entry_matches_filters};
use crate::logs_json::format_logs_export;
use crate::logs_materialize::{materialize_item, record_facets};
use crate::logs_types::{
    CompleteLogFacets, CompleteLogFilter, CompleteLogResponse, DEFAULT_COMPLETE_LOG_LIMIT,
    EphemeralExcludedCounts, LogExportFormat, LogRef, LogSort, LogStream, MAX_COMPLETE_LOG_LIMIT,
    StreamCounts,
};
use crate::problems::{CentralTelemetrySnapshot, available_versions};
use crate::problems_query::summarize_group;
use crate::problems_stats_json::passes_time_filter;
use crate::problems_types::ProblemStatus;

pub fn query_complete_logs(
    snapshot: &CentralTelemetrySnapshot,
    filter: &CompleteLogFilter,
) -> CompleteLogResponse {
    let eff_limit = if filter.limit == 0 {
        DEFAULT_COMPLETE_LOG_LIMIT
    } else {
        filter.limit.min(MAX_COMPLETE_LOG_LIMIT)
    };
    run_complete_logs_scan(snapshot, filter, filter.offset, eff_limit, true)
}

pub fn export_complete_logs(
    snapshot: &CentralTelemetrySnapshot,
    filter: &CompleteLogFilter,
    format: LogExportFormat,
) -> (String, usize) {
    let resp = run_complete_logs_scan(snapshot, filter, 0, usize::MAX, false);
    let count = resp.items.len();
    (format_logs_export(&resp.items, format), count)
}

fn stream_matches(stream: LogStream, log_ref: LogRef) -> bool {
    match stream {
        LogStream::All => true,
        LogStream::Errors => matches!(log_ref, LogRef::Error(_)),
        LogStream::Silent => matches!(log_ref, LogRef::Silent(_, _)),
        LogStream::Problems => {
            matches!(log_ref, LogRef::Error(_) | LogRef::Silent(_, _) | LogRef::Manual(_, _))
        }
        LogStream::Gains => matches!(log_ref, LogRef::Gain(_)),
        LogStream::Routing => matches!(log_ref, LogRef::Routing(_)),
        LogStream::Manual => matches!(log_ref, LogRef::Manual(_, _)),
    }
}

fn run_complete_logs_scan(
    snap: &CentralTelemetrySnapshot,
    filter: &CompleteLogFilter,
    offset: usize,
    limit: usize,
    collect_facets: bool,
) -> CompleteLogResponse {
    let pf = PreparedFilters::build(snap, filter);
    let status_by_fp: HashMap<&str, ProblemStatus> = snap
        .grouped
        .iter()
        .map(|g| {
            let refs: Vec<_> = g.occurrences.iter().collect();
            let sum = summarize_group(g, &refs, snap.state.states.get(&g.fingerprint), snap.now_ms);
            (g.fingerprint.as_str(), sum.status)
        })
        .collect();

    let mut repo_memo: HashMap<String, String> = HashMap::new();
    let mut canon_memo: HashMap<&str, String> = HashMap::new();
    let mut proj_hit_memo: HashMap<&str, bool> = HashMap::new();
    let mut counts = StreamCounts::default();
    let mut eph_excl = EphemeralExcludedCounts {
        projects: snap.ephemeral_excluded.projects,
        transcripts: snap.ephemeral_excluded.transcripts,
        ..EphemeralExcludedCounts::default()
    };
    let (mut sf, mut opf, mut catf, mut agf) =
        (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut total_matched = 0usize;
    let mut items = Vec::with_capacity(limit.min(500));

    let total_entries = snap.log_index.len();
    for pos in 0..total_entries {
        let entry = match filter.sort {
            LogSort::Newest => snap.log_index[pos],
            LogSort::Oldest => snap.log_index[total_entries - 1 - pos],
        };
        if !passes_time_filter(entry.timestamp_ms, snap.now_ms, filter.window_ms, filter.since_ms) {
            continue;
        }
        if !entry_matches_filters(
            snap, entry, &pf, &status_by_fp, &mut repo_memo, &mut canon_memo, &mut proj_hit_memo,
        ) {
            continue;
        }
        if entry.is_ephemeral && filter.hide_ephemeral {
            eph_excl.total += 1;
            match entry.log_ref {
                LogRef::Error(_) => eph_excl.errors += 1,
                LogRef::Silent(_, _) => eph_excl.silent += 1,
                LogRef::Gain(_) => eph_excl.gains += 1,
                LogRef::Routing(_) => eph_excl.routing += 1,
                LogRef::Manual(_, _) => eph_excl.manual += 1,
            }
            continue;
        }
        counts.all += 1;
        match entry.log_ref {
            LogRef::Error(i) => {
                counts.errors += 1;
                counts.problems += 1;
                if snap.error_meta[i as usize].benign {
                    counts.benign_errors += 1;
                }
            }
            LogRef::Silent(_, _) => {
                counts.silent += 1;
                counts.problems += 1;
            }
            LogRef::Manual(_, _) => {
                counts.manual += 1;
                counts.problems += 1;
            }
            LogRef::Gain(_) => counts.gains += 1,
            LogRef::Routing(_) => counts.routing += 1,
        }
        if collect_facets {
            record_facets(snap, entry.log_ref, &mut sf, &mut opf, &mut catf, &mut agf);
        }
        if stream_matches(filter.stream, entry.log_ref) {
            if total_matched >= offset && items.len() < limit {
                items.push(materialize_item(snap, entry, &status_by_fp, &mut repo_memo));
            }
            total_matched += 1;
        }
    }

    let has_more = limit < usize::MAX && offset.saturating_add(items.len()) < total_matched;
    CompleteLogResponse {
        offset,
        limit: if limit == usize::MAX { items.len() } else { limit },
        total_matched,
        has_more,
        sort: filter.sort,
        stream: filter.stream,
        hide_ephemeral: filter.hide_ephemeral,
        stream_counts: counts,
        ephemeral_excluded: eph_excl,
        facets: CompleteLogFacets {
            surfaces: sf.into_iter().collect(),
            operations: opf.into_iter().collect(),
            categories: catf.into_iter().collect(),
            agents: agf.into_iter().collect(),
            versions: if collect_facets { available_versions(snap) } else { Vec::new() },
        },
        history_coverage: snap.history_coverage.clone(),
        items,
    }
}
