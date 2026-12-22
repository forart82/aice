use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::economics::{
    ProjectSystemicEconomics, RepeatReadTracker, calc_pct, compute_rule_break_even_metrics,
};
use crate::economics_rollup::rollup_project_economics;
use crate::env::{
    is_ephemeral_path, is_explicit_project_path_query, resolve_gains_path_with,
    resolve_project_filter_target, std_env,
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
    disambiguate_bare_project_filter, matches_project_with_disambiguated, normalize_root,
};
use crate::project_rollup::canonical_repo_root;
use crate::record::TelemetryEvent;
use crate::routing::{RoutingEvent, compute_routing_stats};

pub fn summarize_ledger() -> GainReport {
    let full = build_gain_report(&GainQuery::default());
    GainReport {
        telemetry_path: full.telemetry_path,
        total_operations: full.total_operations,
        native_chars: full.native_chars,
        aice_chars: full.aice_chars,
        native_cl100k: full.native_cl100k,
        aice_cl100k: full.aice_cl100k,
        saved_cl100k: full.saved_cl100k,
        native_o200k: full.native_o200k,
        aice_o200k: full.aice_o200k,
        saved_o200k: full.saved_o200k,
        end_to_end_verdict: full.economics.end_to_end_verdict,
        routing_stats: full.routing_stats,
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
    events: &[TelemetryEvent],
    errors: &[TelemetryErrorEvent],
    routing: &[RoutingEvent],
) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for ev in events {
        if !ev.project_root.is_empty() { set.insert(normalize_root(&ev.project_root)); }
    }
    for e in errors {
        if !e.project_root.is_empty() { set.insert(normalize_root(&e.project_root)); }
    }
    for r in routing {
        if !r.project_root.is_empty() { set.insert(normalize_root(&r.project_root)); }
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
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let project_filter = query.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let drop_eph = query.drop_ephemeral && project_filter.is_none();
    let known_roots = collect_known_roots(events_in, errors_in, routing_in);
    let mut repo_memo: HashMap<String, String> = HashMap::new();

    let mut resolve_key = |raw: &str| -> String {
        if raw.is_empty() {
            "<unknown>".to_string()
        } else {
            canonical_repo_root(raw, Some(&known_roots), &mut repo_memo)
        }
    };

    let mut filtered_errs: Vec<(String, TelemetryErrorEvent)> = Vec::new();
    for e in errors_in {
        if is_benign_non_error_message(&e.error_message) { continue; }
        let canon_r = resolve_key(&e.project_root);
        if drop_eph && canon_r != "<unknown>" && is_ephemeral_path(Path::new(&canon_r)) { continue; }
        filtered_errs.push((canon_r, e.clone()));
    }

    let mut seen_hashes = BTreeSet::new();
    let mut filtered_ev_pairs: Vec<(String, TelemetryEvent)> = Vec::with_capacity(events_in.len());
    for ev in events_in {
        let canon_r = resolve_key(&ev.project_root);
        if drop_eph && canon_r != "<unknown>" && is_ephemeral_path(Path::new(&canon_r)) { continue; }
        if query.unique && !ev.content_hash.is_empty() && !seen_hashes.insert(ev.content_hash.clone()) { continue; }
        filtered_ev_pairs.push((canon_r, ev.clone()));
    }

    let mut filtered_r_pairs: Vec<(String, RoutingEvent)> = Vec::with_capacity(routing_in.len());
    for rev in routing_in {
        let canon_r = resolve_key(&rev.project_root);
        if drop_eph && canon_r != "<unknown>" && is_ephemeral_path(Path::new(&canon_r)) { continue; }
        filtered_r_pairs.push((canon_r, rev.clone()));
    }

    let disambig = project_filter.and_then(|filter| {
        let ev_iter = filtered_ev_pairs.iter().map(|(r, e)| (r.as_str(), e.project_name.as_str(), e.timestamp_ms));
        let err_iter = filtered_errs.iter().map(|(r, e)| (r.as_str(), e.project_name.as_str(), e.timestamp_ms));
        let r_iter = filtered_r_pairs.iter().map(|(r, e)| (r.as_str(), e.project_name.as_str(), e.timestamp_ms));
        disambiguate_bare_project_filter(filter, &cwd, ev_iter.chain(err_iter).chain(r_iter))
    });

    if let Some(filter) = project_filter {
        let keep = |canon_r: &str, raw_r: &str, pname: &str| {
            matches_project_with_disambiguated(canon_r, pname, filter, &cwd, disambig.as_deref())
                || matches_project_with_disambiguated(raw_r, pname, filter, &cwd, disambig.as_deref())
        };
        filtered_ev_pairs.retain(|(r, e)| keep(r, &e.project_root, &e.project_name));
        filtered_errs.retain(|(r, e)| keep(r, &e.project_root, &e.project_name));
        filtered_r_pairs.retain(|(r, e)| keep(r, &e.project_root, &e.project_name));
    }

    // Group strictly by canonical repo root so every event, error & routing row belongs to EXACTLY ONE project!
    let mut proj_events: BTreeMap<String, Vec<TelemetryEvent>> = BTreeMap::new();
    let mut proj_errors: BTreeMap<String, Vec<TelemetryErrorEvent>> = BTreeMap::new();
    let mut proj_routing: BTreeMap<String, Vec<RoutingEvent>> = BTreeMap::new();
    let mut name_to_key: HashMap<String, String> = HashMap::new();

    for (canon_r, _) in &filtered_ev_pairs {
        if canon_r.contains('/') {
            let base = Path::new(canon_r).file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !base.is_empty() { name_to_key.entry(base.to_ascii_lowercase()).or_insert_with(|| canon_r.clone()); }
        }
    }
    let resolve_bare = |key: &str, pname: &str| -> String {
        if !key.contains('/')
            && !key.contains('\\')
            && key != "<unknown>"
            && let Some(k) = name_to_key
                .get(&key.to_ascii_lowercase())
                .or_else(|| name_to_key.get(&pname.to_ascii_lowercase()))
        {
            return k.clone();
        }
        key.to_string()
    };

    let mut filtered_events: Vec<TelemetryEvent> = Vec::with_capacity(filtered_ev_pairs.len());
    for (canon_r, mut ev) in filtered_ev_pairs {
        let k = resolve_bare(&canon_r, &ev.project_name);
        ev.project_root = k.clone();
        proj_events.entry(k).or_default().push(ev.clone());
        filtered_events.push(ev);
    }
    for (canon_r, err) in filtered_errs {
        let k = resolve_bare(&canon_r, &err.project_name);
        proj_events.entry(k.clone()).or_default();
        proj_errors.entry(k).or_default().push(err);
    }
    let mut routing_events: Vec<RoutingEvent> = Vec::with_capacity(filtered_r_pairs.len());
    for (canon_r, rev) in filtered_r_pairs {
        let k = resolve_bare(&canon_r, &rev.project_name);
        proj_events.entry(k.clone()).or_default();
        proj_routing.entry(k).or_default().push(rev.clone());
        routing_events.push(rev);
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
    let economics = rollup_project_economics(&proj_econ_refs, &filtered_events);

    let (mut read_ops, mut write_ops, mut overhead_ops, mut repeat_reads) = (0, 0, 0, 0);
    let (mut nat_c, mut aice_c, mut sav_c) = (0usize, 0usize, 0isize);
    let (mut nat_1, mut sav_1) = (0usize, 0isize);
    let (mut nat_2, mut aice_2, mut sav_2) = (0usize, 0usize, 0isize);
    let mut trivia_sum = 0usize;
    let mut op_map: BTreeMap<(String, String), OperationBucket> = BTreeMap::new();
    let mut lang_map: BTreeMap<String, LanguageBucket> = BTreeMap::new();
    let mut tracker = RepeatReadTracker::default();

    for ev in &filtered_events {
        if tracker.check_and_advance(ev) { repeat_reads += 1; }
        if ev.is_write { write_ops += 1; } else { read_ops += 1; }
        if ev.realistic_saved() < 0 { overhead_ops += 1; }
        nat_c += ev.native_chars; aice_c += ev.aice_chars; sav_c += ev.saved_chars;
        nat_1 += ev.native_cl100k; sav_1 += ev.saved_cl100k;
        nat_2 += ev.native_o200k; aice_2 += ev.aice_o200k; sav_2 += ev.saved_o200k;
        trivia_sum += ev.preserved_trivia_tokens;
        accumulate_op(&mut op_map, ev);
        accumulate_lang(&mut lang_map, ev);
    }

    let aice_1 = economics.realistic_aice_cl100k;
    let routing_stats = compute_routing_stats(&filtered_events, &routing_events);
    let rbe = compute_rule_break_even_metrics(economics.realistic_saved_cl100k, economics.rule_replay_tax_cl100k);
    let mut by_operation: Vec<OperationBucket> = op_map.into_values().map(finalize_op).collect();
    by_operation.sort_by(|a, b| b.realistic_saved_cl100k.cmp(&a.realistic_saved_cl100k).then(b.calls.cmp(&a.calls)));
    let mut by_language: Vec<LanguageBucket> = lang_map.into_values().map(finalize_lang).collect();
    by_language.sort_by(|a, b| b.realistic_saved_cl100k.cmp(&a.realistic_saved_cl100k).then(b.calls.cmp(&a.calls)));

    let project_detail = project_filter.and_then(|raw_filter| {
        if let Some(first) = projects.first() {
            let pevs = proj_events.get(&first.project_root)?;
            let perrs = proj_errors.get(&first.project_root).map(Vec::as_slice).unwrap_or(&[]);
            let prouting = proj_routing.get(&first.project_root).map(Vec::as_slice).unwrap_or(&[]);
            Some(build_project_detail(&first.project_root, pevs, perrs, prouting))
        } else if is_explicit_project_path_query(raw_filter) || cwd.join(raw_filter).is_dir() {
            let resolved_root = resolve_project_filter_target(Some(raw_filter), &cwd);
            let root_str = resolved_root.display().to_string();
            let perrs = proj_errors.get(&root_str).map(Vec::as_slice).unwrap_or(&[]);
            let prouting = proj_routing.get(&root_str).map(Vec::as_slice).unwrap_or(&[]);
            Some(build_project_detail(&root_str, &[], perrs, prouting))
        } else {
            None
        }
    });

    FullGainReport {
        telemetry_path: ledger_path, unique: query.unique,
        total_operations: filtered_events.len(), read_operations: read_ops, write_operations: write_ops,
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
