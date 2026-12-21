use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::economics::{
    RepeatReadTracker, calc_pct, compute_project_systemic_economics, compute_rule_break_even_metrics,
};
use crate::env::{
    is_ephemeral_path, is_explicit_project_path_query, resolve_gains_path_with,
    resolve_project_filter_target, std_env,
};
use crate::error_log::{
    TelemetryErrorEvent, is_benign_non_error_message, load_non_benign_errors_by_project,
};
use crate::gain_buckets::{
    accumulate_lang, accumulate_op, build_project_detail, finalize_lang, finalize_op,
    get_errors_for_project, get_routing_for_project, summarize_project,
};
pub use crate::gain_types::{
    FileGainBucket, FullGainReport, GainQuery, GainReport, LanguageBucket, OperationBucket,
    ProjectDetailReport, ProjectGainSummary,
};
use crate::ledger::{load_routing_events_for_ledger, load_telemetry_events};
use crate::project_filter::{
    canonical_root_cached_owned, disambiguate_bare_project_filter,
    matches_project_with_disambiguated, normalize_root,
};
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

    let mut errors_by_root: BTreeMap<String, Vec<TelemetryErrorEvent>> = BTreeMap::new();
    for e in errors_in {
        if is_benign_non_error_message(&e.error_message) {
            continue;
        }
        if drop_eph && !e.project_root.is_empty() && is_ephemeral_path(Path::new(&e.project_root)) {
            continue;
        }
        let key = if e.project_root.is_empty() { "<unknown>".into() } else { e.project_root.clone() };
        errors_by_root.entry(key).or_default().push(e.clone());
    }

    let mut filtered_cow: Cow<'_, [TelemetryEvent]> =
        if !drop_eph && !query.unique && project_filter.is_none() {
            Cow::Borrowed(events_in)
        } else {
            let mut seen_hashes = BTreeSet::new();
            let mut vec = Vec::with_capacity(events_in.len());
            for ev in events_in {
                if drop_eph && !ev.project_root.is_empty() && is_ephemeral_path(Path::new(&ev.project_root)) {
                    continue;
                }
                if query.unique && !ev.content_hash.is_empty() && !seen_hashes.insert(ev.content_hash.clone()) {
                    continue;
                }
                vec.push(ev.clone());
            }
            Cow::Owned(vec)
        };
    let mut routing_cow: Cow<'_, [RoutingEvent]> = if !drop_eph && project_filter.is_none() {
        Cow::Borrowed(routing_in)
    } else {
        Cow::Owned(
            routing_in
                .iter()
                .filter(|r| !(drop_eph && !r.project_root.is_empty() && is_ephemeral_path(Path::new(&r.project_root))))
                .cloned()
                .collect(),
        )
    };

    let disambig = project_filter.and_then(|filter| {
        let ev_iter = filtered_cow.iter().map(|e| (e.project_root.as_str(), e.project_name.as_str(), e.timestamp_ms));
        let err_iter = errors_by_root.iter().flat_map(|(r, list)| list.iter().map(move |e| (r.as_str(), e.project_name.as_str(), e.timestamp_ms)));
        let r_iter = routing_cow.iter().map(|r| (r.project_root.as_str(), r.project_name.as_str(), r.timestamp_ms));
        disambiguate_bare_project_filter(filter, &cwd, ev_iter.chain(err_iter).chain(r_iter))
    });

    if let Some(filter) = project_filter {
        filtered_cow.to_mut().retain(|ev| matches_project_with_disambiguated(&ev.project_root, &ev.project_name, filter, &cwd, disambig.as_deref()));
        routing_cow.to_mut().retain(|rev| matches_project_with_disambiguated(&rev.project_root, &rev.project_name, filter, &cwd, disambig.as_deref()));
    }
    let filtered_events: &[TelemetryEvent] = filtered_cow.as_ref();
    let routing_events: &[RoutingEvent] = routing_cow.as_ref();

    // O(1) memoized root resolution eliminates O(N*P) canonicalize() syscalls across hundreds of roots.
    let mut proj_events: BTreeMap<String, Vec<TelemetryEvent>> = BTreeMap::new();
    let mut canon_memo: HashMap<String, String> = HashMap::new();
    let mut canon_to_key: HashMap<String, String> = HashMap::new();
    let mut name_to_key: HashMap<String, String> = HashMap::new();
    let resolve_or_insert = |raw_key: &str,
                             pname: &str,
                             canon_memo: &mut HashMap<String, String>,
                             canon_to_key: &mut HashMap<String, String>,
                             name_to_key: &mut HashMap<String, String>|
     -> (String, bool) {
        let norm = normalize_root(raw_key);
        let is_bare = !norm.contains('/') && !norm.contains('\\') && norm != "<unknown>";
        if is_bare
            && let Some(k) = name_to_key
                .get(&norm.to_ascii_lowercase())
                .or_else(|| name_to_key.get(&pname.to_ascii_lowercase()))
        {
            return (k.clone(), true);
        }
        let canon = canonical_root_cached_owned(&norm, canon_memo);
        if let Some(k) = canon_to_key.get(&canon) {
            return (k.clone(), true);
        }
        canon_to_key.insert(canon, norm.clone());
        if !pname.is_empty() {
            name_to_key.entry(pname.to_ascii_lowercase()).or_insert_with(|| norm.clone());
        }
        (norm, false)
    };

    for ev in filtered_events {
        let key = if ev.project_root.is_empty() { "<unknown>".into() } else { normalize_root(&ev.project_root) };
        let (target_key, _) = resolve_or_insert(&key, &ev.project_name, &mut canon_memo, &mut canon_to_key, &mut name_to_key);
        proj_events.entry(target_key).or_default().push(ev.clone());
    }
    for (err_root, err_list) in &errors_by_root {
        let err_pname = err_list.first().map(|e| e.project_name.as_str()).unwrap_or("root");
        if let Some(filter) = project_filter
            && !matches_project_with_disambiguated(err_root, err_pname, filter, &cwd, disambig.as_deref())
        {
            continue;
        }
        let (target_key, existed) = resolve_or_insert(err_root, err_pname, &mut canon_memo, &mut canon_to_key, &mut name_to_key);
        if !existed {
            proj_events.entry(target_key).or_default();
        }
    }
    let mut routing_by_root: BTreeMap<String, Vec<RoutingEvent>> = BTreeMap::new();
    for rev in routing_events {
        let raw_key = if rev.project_root.is_empty() { "<unknown>".into() } else { normalize_root(&rev.project_root) };
        let (target_key, existed) = resolve_or_insert(&raw_key, &rev.project_name, &mut canon_memo, &mut canon_to_key, &mut name_to_key);
        if !existed {
            proj_events.entry(target_key).or_default();
        }
        routing_by_root.entry(raw_key).or_default().push(rev.clone());
    }

    let mut all_errors = Vec::new();
    let mut projects = Vec::with_capacity(proj_events.len());
    for (root, pevs) in &proj_events {
        let pname = pevs
            .first()
            .map(|e| e.project_name.as_str())
            .or_else(|| errors_by_root.get(root).and_then(|es| es.first()).map(|e| e.project_name.as_str()))
            .or_else(|| routing_by_root.get(root).and_then(|rs| rs.first()).map(|r| r.project_name.as_str()))
            .or_else(|| Path::new(root).file_name().and_then(|s| s.to_str()))
            .filter(|s| !s.is_empty())
            .unwrap_or("root");
        let perrs = get_errors_for_project(&errors_by_root, root, pname);
        let prouting = get_routing_for_project(&routing_by_root, root);
        all_errors.extend(perrs.iter().cloned());
        projects.push(summarize_project(root, pname, pevs, &perrs, &prouting));
    }
    projects.sort_by_key(|b| std::cmp::Reverse(b.economics.realistic_saved_cl100k));

    let (mut read_ops, mut write_ops, mut overhead_ops, mut repeat_reads) = (0, 0, 0, 0);
    let (mut nat_c, mut aice_c, mut sav_c) = (0usize, 0usize, 0isize);
    let (mut nat_1, mut aice_1, mut sav_1) = (0usize, 0usize, 0isize);
    let (mut nat_2, mut aice_2, mut sav_2) = (0usize, 0usize, 0isize);
    let mut trivia_sum = 0usize;
    let mut op_map: BTreeMap<(String, String), OperationBucket> = BTreeMap::new();
    let mut lang_map: BTreeMap<String, LanguageBucket> = BTreeMap::new();
    let mut tracker = RepeatReadTracker::default();

    for ev in filtered_events {
        if tracker.check_and_advance(ev) { repeat_reads += 1; }
        if ev.is_write { write_ops += 1; } else { read_ops += 1; }
        if ev.realistic_saved() <= 0 { overhead_ops += 1; }
        nat_c += ev.native_chars; aice_c += ev.aice_chars; sav_c += ev.saved_chars;
        nat_1 += ev.native_cl100k; aice_1 += ev.aice_cl100k; sav_1 += ev.saved_cl100k;
        nat_2 += ev.native_o200k; aice_2 += ev.aice_o200k; sav_2 += ev.saved_o200k;
        trivia_sum += ev.preserved_trivia_tokens;
        accumulate_op(&mut op_map, ev);
        accumulate_lang(&mut lang_map, ev);
    }

    let economics = compute_project_systemic_economics(filtered_events, &all_errors);
    let routing_stats = compute_routing_stats(filtered_events, routing_events);
    let rbe = compute_rule_break_even_metrics(economics.realistic_saved_cl100k);
    let mut by_operation: Vec<OperationBucket> = op_map.into_values().map(finalize_op).collect();
    by_operation.sort_by(|a, b| b.realistic_saved_cl100k.cmp(&a.realistic_saved_cl100k).then(b.calls.cmp(&a.calls)));
    let mut by_language: Vec<LanguageBucket> = lang_map.into_values().map(finalize_lang).collect();
    by_language.sort_by(|a, b| b.realistic_saved_cl100k.cmp(&a.realistic_saved_cl100k).then(b.calls.cmp(&a.calls)));

    let project_detail = project_filter.and_then(|raw_filter| {
        if let Some(first) = projects.first() {
            let pevs = proj_events.get(&first.project_root)?;
            let perrs = get_errors_for_project(&errors_by_root, &first.project_root, &first.project_name);
            let prouting = get_routing_for_project(&routing_by_root, &first.project_root);
            Some(build_project_detail(&first.project_root, pevs, &perrs, &prouting))
        } else if is_explicit_project_path_query(raw_filter) || cwd.join(raw_filter).is_dir() {
            let resolved_root = resolve_project_filter_target(Some(raw_filter), &cwd);
            let root_str = resolved_root.display().to_string();
            let pname = resolved_root.file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("root");
            let perrs = get_errors_for_project(&errors_by_root, &root_str, pname);
            let prouting = get_routing_for_project(&routing_by_root, &root_str);
            Some(build_project_detail(&root_str, &[], &perrs, &prouting))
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
