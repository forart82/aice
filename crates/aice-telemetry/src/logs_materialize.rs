use std::collections::{BTreeSet, HashMap};

use crate::error_log::is_legacy_truncated_error_message;
use crate::logs_index::canonical_display_root;
use crate::logs_types::{CompleteLogItem, CompleteLogMetrics, LogIndexEntry, LogRef};
use crate::problems::CentralTelemetrySnapshot;
use crate::problems_types::ProblemStatus;
use crate::routing::is_expected_bypass_reason;

pub(crate) fn record_facets(
    snap: &CentralTelemetrySnapshot,
    log_ref: LogRef,
    sf: &mut BTreeSet<String>,
    opf: &mut BTreeSet<String>,
    catf: &mut BTreeSet<String>,
    agf: &mut BTreeSet<String>,
) {
    let mut push = |s: &str, o: &str, c: &str, a: &str| {
        if !s.is_empty() && sf.len() < 32 { sf.insert(s.to_string()); }
        if !o.is_empty() && opf.len() < 64 { opf.insert(o.to_string()); }
        if !c.is_empty() && catf.len() < 128 { catf.insert(c.to_string()); }
        if !a.is_empty() && agf.len() < 32 { agf.insert(a.to_string()); }
    };
    match log_ref {
        LogRef::Error(i) => {
            let e = &snap.errors_events[i as usize];
            push(&e.surface, &e.operation, &snap.error_meta[i as usize].category, &e.agent);
        }
        LogRef::Silent(g, o) | LogRef::Manual(g, o) => {
            let gr = &snap.grouped[g as usize];
            let oc = &gr.occurrences[o as usize];
            push(&oc.surface, &oc.operation, &gr.category, &oc.agent);
        }
        LogRef::Gain(i) => {
            let ev = &snap.gains_events[i as usize];
            let cat = if ev.is_cli_error() { "cli_error" } else if ev.is_write { "write" } else if ev.is_search_mode { "search" } else { "read" };
            push(&ev.surface, &ev.operation, cat, &ev.agent);
        }
        LogRef::Routing(i) => {
            let r = &snap.routing_events[i as usize];
            let c = if r.reason.is_empty() { r.routing.as_str() } else { r.reason.as_str() };
            push(&r.surface, &r.routing, c, &r.agent);
        }
    }
}

pub(crate) fn materialize_item(
    snap: &CentralTelemetrySnapshot,
    entry: LogIndexEntry,
    status_by_fp: &HashMap<&str, ProblemStatus>,
    repo_memo: &mut HashMap<String, String>,
) -> CompleteLogItem {
    match entry.log_ref {
        LogRef::Error(i) => {
            let e = &snap.errors_events[i as usize];
            let m = &snap.error_meta[i as usize];
            let (pr, pn) = canonical_display_root(&e.project_root, entry.is_ephemeral, None, repo_memo);
            let ps = status_by_fp.get(m.fingerprint.as_str()).map(|s| s.as_str().to_string());
            CompleteLogItem {
                log_id: format!("err:{i}"), stream: "errors", timestamp_ms: e.timestamp_ms,
                project_root: pr, project_name: pn, raw_project_root: e.project_root.clone(),
                is_ephemeral: entry.is_ephemeral, surface: e.surface.clone(), agent: e.agent.clone(),
                operation: e.operation.clone(), file_path: e.file_path.clone(), aice_version: e.aice_version.clone(),
                outcome: if m.benign { "benign".into() } else { "error".into() }, benign: m.benign,
                problem_id: (!m.benign).then(|| m.problem_id.clone()), problem_status: ps,
                fingerprint: Some(m.fingerprint.clone()), category: m.category.clone(), title: m.title.clone(),
                message: e.error_message.clone(),
                legacy_truncated: is_legacy_truncated_error_message(&e.error_message),
                metrics: CompleteLogMetrics { wasted_tokens: e.wasted_input_tokens, extra_turns: Some(0), ..Default::default() },
                turn_replay: Vec::new(),
            }
        }
        LogRef::Silent(g_idx, o_idx) | LogRef::Manual(g_idx, o_idx) => {
            let g = &snap.grouped[g_idx as usize];
            let o = &g.occurrences[o_idx as usize];
            let is_manual = matches!(entry.log_ref, LogRef::Manual(_, _));
            let (pr, pn) = canonical_display_root(&o.project_root, entry.is_ephemeral, None, repo_memo);
            let ps = status_by_fp.get(g.fingerprint.as_str()).map(|s| s.as_str().to_string());
            CompleteLogItem {
                log_id: format!("{}:{g_idx}:{o_idx}", if is_manual { "man" } else { "sil" }),
                stream: if is_manual { "manual" } else { "silent" }, timestamp_ms: o.timestamp_ms,
                project_root: pr, project_name: pn, raw_project_root: o.project_root.clone(),
                is_ephemeral: entry.is_ephemeral, surface: o.surface.clone(), agent: o.agent.clone(),
                operation: o.operation.clone(), file_path: o.file_path.clone(), aice_version: o.aice_version.clone(),
                outcome: ps.clone().unwrap_or_else(|| "open".into()), benign: false,
                problem_id: Some(g.id.clone()), problem_status: ps, fingerprint: Some(g.fingerprint.clone()),
                category: g.category.clone(), title: g.title.clone(), message: o.message.clone(),
                legacy_truncated: false,
                metrics: CompleteLogMetrics { wasted_tokens: Some(o.wasted_tokens), extra_turns: Some(o.extra_turns), ..Default::default() },
                turn_replay: o.turn_replay.clone(),
            }
        }
        LogRef::Gain(i) => {
            let ev = &snap.gains_events[i as usize];
            let (pr, pn) = canonical_display_root(&ev.project_root, entry.is_ephemeral, None, repo_memo);
            let rn = ev.realistic_native();
            let rs = ev.realistic_saved();
            let outcome = if ev.is_cli_error() { "error" } else if rs > 0 { "win" } else if rs < 0 { "loss" } else { "neutral" };
            let cat = if ev.is_cli_error() { "cli_error" } else if ev.is_write { "write" } else if ev.is_search_mode { "search" } else { "read" };
            let msg = format!("{} {} ({}): native={}t aice={}t realistic={}t delta={:+}t", ev.operation, ev.file_path, ev.language, ev.native_cl100k, ev.aice_cl100k, rn, rs);
            CompleteLogItem {
                log_id: format!("gain:{i}"), stream: "gains", timestamp_ms: ev.timestamp_ms,
                project_root: pr, project_name: pn, raw_project_root: ev.project_root.clone(),
                is_ephemeral: entry.is_ephemeral, surface: ev.surface.clone(), agent: ev.agent.clone(),
                operation: ev.operation.clone(), file_path: ev.file_path.clone(), aice_version: ev.aice_version.clone(),
                outcome: outcome.into(), benign: false, problem_id: None, problem_status: None, fingerprint: None,
                category: cat.into(), title: format!("{} ({})", ev.operation, ev.language), message: msg,
                legacy_truncated: false,
                metrics: CompleteLogMetrics {
                    wasted_tokens: ev.wasted_input_tokens, native_chars: Some(ev.native_chars), aice_chars: Some(ev.aice_chars),
                    native_cl100k: Some(ev.native_cl100k), aice_cl100k: Some(ev.aice_cl100k),
                    realistic_native_cl100k: Some(rn), realistic_saved_cl100k: Some(rs),
                    hook_routed: Some(ev.hook_routed), language: Some(ev.language.clone()),
                    is_write: Some(ev.is_write), is_search_mode: Some(ev.is_search_mode), is_truncated: Some(ev.is_truncated()),
                    read_flags: ev.read_flags.clone(), multi_files: ev.multi_files.clone(),
                    content_hash: (!ev.content_hash.is_empty()).then(|| ev.content_hash.clone()),
                    ..Default::default()
                },
                turn_replay: Vec::new(),
            }
        }
        LogRef::Routing(i) => {
            let r = &snap.routing_events[i as usize];
            let ver = snap.routing_versions.get(i as usize).and_then(|v| v.clone());
            let (pr, pn) = canonical_display_root(&r.project_root, entry.is_ephemeral, None, repo_memo);
            let exp_bypass = r.routing == "fallback" && is_expected_bypass_reason(&r.reason);
            let outcome = if r.routing == "hook_blocked" { "blocked" } else if exp_bypass { "bypass" } else if r.routing == "fallback" { "fallback" } else { "ok" };
            let cat = if r.reason.is_empty() { r.routing.clone() } else { r.reason.clone() };
            let msg = format!("routing={} tool={} reason={} target={}", r.routing, r.tool, r.reason, r.target);
            CompleteLogItem {
                log_id: format!("rt:{i}"), stream: "routing", timestamp_ms: r.timestamp_ms,
                project_root: pr, project_name: pn, raw_project_root: r.project_root.clone(),
                is_ephemeral: entry.is_ephemeral, surface: r.surface.clone(), agent: r.agent.clone(),
                operation: r.routing.clone(), file_path: r.target.clone(), aice_version: ver,
                outcome: outcome.into(), benign: exp_bypass, problem_id: None, problem_status: None, fingerprint: None,
                category: cat, title: format!("{} ({})", r.routing, r.tool), message: msg, legacy_truncated: false,
                metrics: CompleteLogMetrics {
                    voluntary: Some(r.voluntary), is_expected_bypass: Some(exp_bypass),
                    routing_action: Some(r.routing.clone()), routing_reason: Some(r.reason.clone()),
                    tool: Some(r.tool.clone()), ..Default::default()
                },
                turn_replay: Vec::new(),
            }
        }
    }
}
