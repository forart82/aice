use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::economics::{
    ProjectSystemicEconomics, RepeatReadTracker, calc_pct, compute_rule_break_even_metrics,
};
use crate::economics_rollup::rollup_project_economics;
use crate::env::{
    is_ephemeral_path, is_explicit_project_path_query, is_raw_or_canon_ephemeral,
    resolve_gains_path_with, resolve_project_filter_target, std_env,
};
use crate::error_log::{
    TelemetryErrorEvent, is_benign_non_error_message, load_non_benign_errors_by_project,
};
use crate::gain_buckets::{
    accumulate_lang, accumulate_op, build_project_detail, finalize_lang, finalize_op,
    summarize_project,
};
pub use crate::gain_types::{
    FileGainBucket, FullGainReport, GainQuery, GainReport, LanguageBucket, OperationBucket,
    ProjectDetailReport, ProjectGainSummary,
};
use crate::ledger::{load_routing_events_for_ledger, load_telemetry_events};
use crate::project_filter::{
    ProjectFilterMatcher, disambiguate_bare_project_filter, matches_project_with_disambiguated,
    normalize_root,
};
use crate::project_rollup::canonical_repo_root;
use crate::record::TelemetryEvent;
use crate::routing::{RoutingEvent, compute_routing_stats_refs};

pub fn summarize_ledger() -> GainReport {
    let full = build_gain_report(&GainQuery::default());
    GainReport {
        telemetry_path: full.telemetry_path, total_operations: full.total_operations,
        native_chars: full.native_chars, aice_chars: full.aice_chars,
        native_cl100k: full.native_cl100k, aice_cl100k: full.aice_cl100k, saved_cl100k: full.saved_cl100k,
        native_o200k: full.native_o200k, aice_o200k: full.aice_o200k, saved_o200k: full.saved_o200k,
        end_to_end_verdict: full.economics.end_to_end_verdict, routing_stats: full.routing_stats,
    }
}

pub fn matches_project_filter(ev: &TelemetryEvent, filter: &str, cwd: &Path) -> bool {
    matches_project_with_disambiguated(&ev.project_root, &ev.project_name, filter, cwd, None)
}

pub fn build_gain_report(query: &GainQuery) -> FullGainReport {
    let mut report = build_gain_report_core(query);
    let include_default_tr =
        !crate::env::has_telemetry_override_with(query.telemetry_path.as_deref(), &std_env)
            || std_env("AICE_TRANSCRIPTS_DIR").is_some();
    let (counts, top) = crate::problems::summarize_problems_for_cli(
        query.telemetry_path.as_deref(),
        None,
        query.project.as_deref(),
        query.drop_ephemeral && query.project.is_none(),
        include_default_tr,
    );
    if let Some(ref mut d) = report.project_detail {
        d.problem_counts = counts.clone();
        d.top_problems = top.clone();
    }
    report.problem_counts = counts;
    report.top_problems = top;
    report
}

pub(crate) fn build_gain_report_core(query: &GainQuery) -> FullGainReport {
    let ledger_path = resolve_gains_path_with(query.telemetry_path.as_deref(), &std_env);
    let project_filter = query.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let drop_eph = query.drop_ephemeral && project_filter.is_none();
    let events = load_telemetry_events(&ledger_path, drop_eph);
    let errors: Vec<TelemetryErrorEvent> = load_non_benign_errors_by_project(&ledger_path, drop_eph)
        .into_values()
        .flatten()
        .collect();
    let routing = load_routing_events_for_ledger(&ledger_path, drop_eph);
    build_gain_report_from_slices(ledger_path, query, &events, &errors, &routing)
}

fn collect_known_roots(
    events: &[&TelemetryEvent],
    errors: &[&TelemetryErrorEvent],
    routing: &[&RoutingEvent],
) -> BTreeSet<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut set = BTreeSet::new();
    for r in events.iter().map(|e| e.project_root.as_str())
        .chain(errors.iter().map(|e| e.project_root.as_str()))
        .chain(routing.iter().map(|e| e.project_root.as_str()))
    {
        if !r.is_empty() && seen.insert(r) { set.insert(normalize_root(r)); }
    }
    set
}

pub fn build_gain_report_from_slices(
    ledger_path: PathBuf,
    query: &GainQuery,
    events_in: &[TelemetryEvent],
    errors_in: &[TelemetryErrorEvent],
    routing_in: &[RoutingEvent],
) -> FullGainReport {
    let evs: Vec<&TelemetryEvent> = events_in.iter().collect();
    let errs: Vec<&TelemetryErrorEvent> = errors_in.iter().collect();
    let rts: Vec<&RoutingEvent> = routing_in.iter().collect();
    build_gain_report_from_refs(ledger_path, query, &evs, &errs, &rts, true)
}

pub(crate) fn build_gain_report_from_refs(
    ledger_path: PathBuf,
    query: &GainQuery,
    events_in: &[&TelemetryEvent],
    errors_in: &[&TelemetryErrorEvent],
    routing_in: &[&RoutingEvent],
    include_detail: bool,
) -> FullGainReport {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let project_filter = query.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let drop_eph = query.drop_ephemeral
        && project_filter.is_none_or(|pf| is_explicit_project_path_query(pf) && !is_ephemeral_path(Path::new(pf)));
    let known_roots = collect_known_roots(events_in, errors_in, routing_in);
    let mut repo_memo: HashMap<String, String> = HashMap::new();
    let mut raw_to_idx: HashMap<String, (usize, bool)> = HashMap::new();
    let mut roots_pool: Vec<String> = Vec::new();
    let mut resolve_idx = |raw: &str| -> (usize, bool) {
        if let Some(&hit) = raw_to_idx.get(raw) { return hit; }
        let canon = if raw.is_empty() { "<unknown>".to_string() } else { canonical_repo_root(raw, Some(&known_roots), &mut repo_memo) };
        let eph = drop_eph && is_raw_or_canon_ephemeral(raw, &canon);
        let idx = roots_pool.len();
        roots_pool.push(canon);
        raw_to_idx.insert(raw.to_string(), (idx, eph));
        (idx, eph)
    };

    let mut filtered_errs: Vec<(usize, &TelemetryErrorEvent)> = Vec::new();
    for &e in errors_in {
        if is_benign_non_error_message(&e.error_message) { continue; }
        let (idx, eph) = resolve_idx(&e.project_root);
        if !eph { filtered_errs.push((idx, e)); }
    }
    let mut seen_hashes: HashSet<&str> = HashSet::new();
    let mut filtered_ev_pairs: Vec<(usize, &TelemetryEvent)> = Vec::with_capacity(events_in.len());
    for &ev in events_in {
        let (idx, eph) = resolve_idx(&ev.project_root);
        if eph { continue; }
        if query.unique && !ev.content_hash.is_empty() && !seen_hashes.insert(ev.content_hash.as_str()) { continue; }
        filtered_ev_pairs.push((idx, ev));
    }
    let mut filtered_r_pairs: Vec<(usize, &RoutingEvent)> = Vec::with_capacity(routing_in.len());
    for &rev in routing_in {
        let (idx, eph) = resolve_idx(&rev.project_root);
        if !eph { filtered_r_pairs.push((idx, rev)); }
    }

    let disambig = project_filter.and_then(|filter| {
        let ev_iter = filtered_ev_pairs.iter().map(|&(i, e)| (roots_pool[i].as_str(), e.project_name.as_str(), e.timestamp_ms));
        let err_iter = filtered_errs.iter().map(|&(i, e)| (roots_pool[i].as_str(), e.project_name.as_str(), e.timestamp_ms));
        let r_iter = filtered_r_pairs.iter().map(|&(i, e)| (roots_pool[i].as_str(), e.project_name.as_str(), e.timestamp_ms));
        disambiguate_bare_project_filter(filter, &cwd, ev_iter.chain(err_iter).chain(r_iter))
    });

    if let Some(filter) = project_filter {
        let mut matcher = ProjectFilterMatcher::new(filter, &cwd, disambig);
        filtered_ev_pairs.retain(|&(i, e)| matcher.matches(&roots_pool[i], &e.project_name) || matcher.matches(&e.project_root, &e.project_name));
        filtered_errs.retain(|&(i, e)| matcher.matches(&roots_pool[i], &e.project_name) || matcher.matches(&e.project_root, &e.project_name));
        filtered_r_pairs.retain(|&(i, e)| matcher.matches(&roots_pool[i], &e.project_name) || matcher.matches(&e.project_root, &e.project_name));
    }

    // Group strictly by canonical repo root so every event, error & routing row belongs to EXACTLY ONE project!
    let mut proj_events: BTreeMap<String, Vec<TelemetryEvent>> = BTreeMap::new();
    let mut proj_errors: BTreeMap<String, Vec<TelemetryErrorEvent>> = BTreeMap::new();
    let mut proj_routing: BTreeMap<String, Vec<RoutingEvent>> = BTreeMap::new();
    let mut name_to_key: HashMap<String, String> = HashMap::new();

    for &(idx, _) in &filtered_ev_pairs {
        let canon_r = &roots_pool[idx];
        if canon_r.contains('/') {
            let base = Path::new(canon_r).file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !base.is_empty() { name_to_key.entry(base.to_ascii_lowercase()).or_insert_with(|| canon_r.clone()); }
        }
    }
    let resolve_bare = |key: &str, pname: &str| -> String {
        if !key.contains('/') && !key.contains('\\') && key != "<unknown>"
            && let Some(k) = name_to_key.get(&key.to_ascii_lowercase()).or_else(|| name_to_key.get(&pname.to_ascii_lowercase()))
        {
            return k.clone();
        }
        key.to_string()
    };

    for (idx, ev_ref) in filtered_ev_pairs {
        let k = resolve_bare(&roots_pool[idx], &ev_ref.project_name);
        let mut ev = ev_ref.clone();
        ev.project_root = k.clone();
        proj_events.entry(k).or_default().push(ev);
    }
    for (idx, err) in filtered_errs {
        let k = resolve_bare(&roots_pool[idx], &err.project_name);
        proj_events.entry(k.clone()).or_default();
        proj_errors.entry(k).or_default().push(err.clone());
    }
    for (idx, rev) in filtered_r_pairs {
        let k = resolve_bare(&roots_pool[idx], &rev.project_name);
        proj_events.entry(k.clone()).or_default();
        proj_routing.entry(k).or_default().push(rev.clone());
    }

    let mut projects = Vec::with_capacity(proj_events.len());
    for (root, pevs) in &proj_events {
        let pname = Path::new(root)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .or_else(|| pevs.first().map(|e| e.project_name.as_str()).filter(|s| !s.is_empty()))
            .unwrap_or("root");
        let perrs = proj_errors.get(root).map(Vec::as_slice).unwrap_or(&[]);
        let prouting = proj_routing.get(root).map(Vec::as_slice).unwrap_or(&[]);
        projects.push(summarize_project(root, pname, pevs, perrs, prouting));
    }
    projects.sort_by_key(|b| std::cmp::Reverse(b.economics.realistic_saved_cl100k));

    // Exact additive global economics = ROLLUP of per-project economics (guarantees SUM(projects) == GLOBAL with 0 diff!).
    let proj_econ_refs: Vec<&ProjectSystemicEconomics> = projects.iter().map(|p| &p.economics).collect();
    let economics = if projects.len() == 1 {
        projects[0].economics.clone()
    } else {
        let all_evs: Vec<TelemetryEvent> = proj_events.values().flatten().cloned().collect();
        rollup_project_economics(&proj_econ_refs, &all_evs)
    };

    let (mut total_ops, mut read_ops, mut write_ops, mut overhead_ops, mut repeat_reads) = (0, 0, 0, 0, 0);
    let (mut nat_c, mut aice_c, mut sav_c) = (0usize, 0usize, 0isize);
    let (mut nat_1, mut sav_1) = (0usize, 0isize);
    let (mut nat_2, mut aice_2, mut sav_2) = (0usize, 0usize, 0isize);
    let mut trivia_sum = 0usize;
    let mut op_map: BTreeMap<(String, String), OperationBucket> = BTreeMap::new();
    let mut lang_map: BTreeMap<String, LanguageBucket> = BTreeMap::new();
    let single_proj_rrc = (projects.len() == 1).then(|| projects[0].repeat_read_calls);
    let mut tracker = RepeatReadTracker::default();

    for ev in proj_events.values().flatten() {
        total_ops += 1;
        if single_proj_rrc.is_none() && tracker.check_and_advance(ev) { repeat_reads += 1; }
        if ev.is_write { write_ops += 1; } else { read_ops += 1; }
        if ev.realistic_saved() < 0 { overhead_ops += 1; }
        nat_c += ev.native_chars; aice_c += ev.aice_chars; sav_c += ev.saved_chars;
        nat_1 += ev.native_cl100k; sav_1 += ev.saved_cl100k;
        nat_2 += ev.native_o200k; aice_2 += ev.aice_o200k; sav_2 += ev.saved_o200k;
        trivia_sum += ev.preserved_trivia_tokens;
        accumulate_op(&mut op_map, ev);
        accumulate_lang(&mut lang_map, ev);
    }
    if let Some(rrc) = single_proj_rrc { repeat_reads = rrc; }

    let aice_1 = economics.realistic_aice_cl100k;
    let routing_stats = if projects.len() == 1 {
        projects[0].routing_stats.clone()
    } else {
        compute_routing_stats_refs(proj_events.values().flatten(), proj_routing.values().flatten())
    };
    let rbe = compute_rule_break_even_metrics(economics.realistic_saved_cl100k, economics.rule_replay_tax_cl100k);
    let mut by_operation: Vec<OperationBucket> = op_map.into_values().map(finalize_op).collect();
    by_operation.sort_by(|a, b| b.realistic_saved_cl100k.cmp(&a.realistic_saved_cl100k).then(b.calls.cmp(&a.calls)));
    let mut by_language: Vec<LanguageBucket> = lang_map.into_values().map(finalize_lang).collect();
    by_language.sort_by(|a, b| b.realistic_saved_cl100k.cmp(&a.realistic_saved_cl100k).then(b.calls.cmp(&a.calls)));

    let project_detail = include_detail.then_some(project_filter).flatten().and_then(|raw_filter| {
        if let Some(first) = projects.first() {
            let pevs = proj_events.get(&first.project_root)?;
            let perrs = proj_errors.get(&first.project_root).map(Vec::as_slice).unwrap_or(&[]);
            let prouting = proj_routing.get(&first.project_root).map(Vec::as_slice).unwrap_or(&[]);
            Some(build_project_detail(&first.project_root, pevs, perrs, prouting))
        } else if is_explicit_project_path_query(raw_filter) || cwd.join(raw_filter).is_dir() {
            let root_str = resolve_project_filter_target(Some(raw_filter), &cwd).display().to_string();
            let perrs = proj_errors.get(&root_str).map(Vec::as_slice).unwrap_or(&[]);
            let prouting = proj_routing.get(&root_str).map(Vec::as_slice).unwrap_or(&[]);
            Some(build_project_detail(&root_str, &[], perrs, prouting))
        } else {
            None
        }
    });

    FullGainReport {
        telemetry_path: ledger_path, unique: query.unique,
        total_operations: total_ops, read_operations: read_ops, write_operations: write_ops,
        overhead_operations: overhead_ops, repeat_read_calls: repeat_reads,
        native_chars: nat_c, aice_chars: aice_c, saved_chars: sav_c, char_savings_pct: calc_pct(sav_c, nat_c),
        native_cl100k: nat_1, aice_cl100k: aice_1, saved_cl100k: sav_1, cl100k_savings_pct: calc_pct(sav_1, nat_1),
        native_o200k: nat_2, aice_o200k: aice_2, saved_o200k: sav_2, o200k_savings_pct: calc_pct(sav_2, nat_2),
        rule_budget_cl100k: rbe.rule_budget_cl100k, net_after_rule_budget_cl100k: rbe.net_after_rule_budget_cl100k,
        rule_break_even_multiple: rbe.rule_break_even_multiple, rule_break_even_reached: rbe.rule_break_even_reached,
        total_realistic_native_cl100k: economics.realistic_native_cl100k,
        total_realistic_saved_cl100k: economics.realistic_saved_cl100k,
        realistic_saved_cl100k_pct: calc_pct(economics.realistic_saved_cl100k, economics.realistic_native_cl100k),
        total_preserved_trivia_tokens: trivia_sum, economics, routing_stats, by_operation, by_language,
        projects, project_detail, problem_counts: Default::default(), top_problems: Vec::new(),
    }
}
