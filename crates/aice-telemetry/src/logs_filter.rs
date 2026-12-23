use std::collections::HashMap;
use std::path::PathBuf;

use crate::env::is_explicit_project_path_query;
use crate::error_norm::category_slug;
use crate::logs_types::{CompleteLogFilter, LogIndexEntry, LogRef};
use crate::problems::CentralTelemetrySnapshot;
use crate::problems_filter_ext::version_matches;
use crate::problems_types::ProblemStatus;
use crate::project_filter::{ExplicitPathMatcher, matches_bare_name};
use crate::project_rollup::canonical_repo_root;
use crate::routing::is_expected_bypass_reason;

pub(crate) struct PreparedFilters<'a> {
    pub proj_opt: Option<&'a str>,
    pub explicit_matcher: Option<ExplicitPathMatcher>,
    pub pf_canon: Option<String>,
    pub ver_opt: Option<&'a str>,
    pub surface_opt: Option<&'a str>,
    pub op_opt: Option<&'a str>,
    pub cat_opt: Option<&'a str>,
    pub fp_opt: Option<String>,
    pub status_opt: Option<String>,
    pub q_lower: Option<String>,
}

impl<'a> PreparedFilters<'a> {
    pub(crate) fn build(snap: &CentralTelemetrySnapshot, f: &'a CompleteLogFilter) -> Self {
        let non_all = |opt: &'a Option<String>| -> Option<&'a str> {
            opt.as_deref().map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        };
        let proj_opt = f.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let explicit_matcher = proj_opt
            .filter(|pf| is_explicit_project_path_query(pf))
            .map(|pf| ExplicitPathMatcher::new(pf, &cwd));
        let mut rm = HashMap::new();
        let pf_canon = proj_opt.map(|pf| canonical_repo_root(pf, None, &mut rm));
        let mut fp_opt = f.fingerprint.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if fp_opt.is_none() && let Some(pid) = f.problem_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            fp_opt = snap.grouped.iter().find(|g| g.id == pid || g.fingerprint == pid).map(|g| g.fingerprint.clone())
                .or_else(|| snap.error_meta.iter().find(|m| m.problem_id == pid || m.fingerprint == pid).map(|m| m.fingerprint.clone()))
                .or_else(|| Some(format!("__unmatched_problem_id:{pid}")));
        }
        Self {
            proj_opt, explicit_matcher, pf_canon,
            ver_opt: non_all(&f.version),
            surface_opt: non_all(&f.surface),
            op_opt: non_all(&f.operation),
            cat_opt: non_all(&f.category),
            fp_opt,
            status_opt: non_all(&f.status).map(str::to_ascii_lowercase),
            q_lower: f.query.as_deref().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()),
        }
    }
}

fn cat_matches(actual: &str, wanted: &str) -> bool {
    actual.eq_ignore_ascii_case(wanted) || category_slug(actual) == category_slug(wanted)
}

fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    !haystack.is_empty() && haystack.to_ascii_lowercase().contains(needle_lower)
}

#[allow(clippy::too_many_arguments)]
fn matches_project<'a>(
    raw_root: &'a str, proj_name: &str, pf: &PreparedFilters<'_>,
    repo_memo: &mut HashMap<String, String>, canon_memo: &mut HashMap<&'a str, String>,
    hit_memo: &mut HashMap<&'a str, bool>,
) -> bool {
    let Some(wanted) = pf.proj_opt else { return true; };
    if let Some(&h) = hit_memo.get(raw_root) { return h; }
    let hit = if let Some(ref em) = pf.explicit_matcher {
        em.matches(raw_root, canon_memo)
            || pf.pf_canon.as_deref() == Some(canonical_repo_root(raw_root, None, repo_memo).as_str())
    } else {
        let cr = canonical_repo_root(raw_root, None, repo_memo);
        matches_bare_name(&cr, proj_name, wanted) || matches_bare_name(raw_root, proj_name, wanted)
    };
    hit_memo.insert(raw_root, hit);
    hit
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn entry_matches_filters<'a>(
    snap: &'a CentralTelemetrySnapshot,
    entry: LogIndexEntry,
    pf: &PreparedFilters<'_>,
    status_by_fp: &HashMap<&str, ProblemStatus>,
    repo_memo: &mut HashMap<String, String>,
    canon_memo: &mut HashMap<&'a str, String>,
    proj_hit_memo: &mut HashMap<&'a str, bool>,
) -> bool {
    match entry.log_ref {
        LogRef::Error(i) => {
            let e = &snap.errors_events[i as usize];
            let m = &snap.error_meta[i as usize];
            if !matches_project(&e.project_root, &e.project_name, pf, repo_memo, canon_memo, proj_hit_memo) { return false; }
            if let Some(vf) = pf.ver_opt && !version_matches(e.aice_version.as_deref(), vf) { return false; }
            if let Some(s) = pf.surface_opt && !e.surface.eq_ignore_ascii_case(s) { return false; }
            if let Some(o) = pf.op_opt && !e.operation.eq_ignore_ascii_case(o) { return false; }
            if let Some(c) = pf.cat_opt && !cat_matches(&m.category, c) { return false; }
            if let Some(ref fp) = pf.fp_opt && m.fingerprint != *fp { return false; }
            if let Some(ref st) = pf.status_opt {
                let ps = status_by_fp.get(m.fingerprint.as_str()).copied();
                let ok = match st.as_str() {
                    "error" => !m.benign,
                    "benign" => m.benign,
                    "open" => ps == Some(ProblemStatus::Open),
                    "solved" => ps == Some(ProblemStatus::Solved),
                    _ => false,
                };
                if !ok { return false; }
            }
            if let Some(ref q) = pf.q_lower {
                let hit = contains_ci(&e.error_message, q) || contains_ci(&e.file_path, q)
                    || contains_ci(&e.operation, q) || contains_ci(&m.category, q)
                    || contains_ci(&m.fingerprint, q) || contains_ci(&m.title, q)
                    || contains_ci(&e.project_root, q) || contains_ci(&e.surface, q) || contains_ci(&e.agent, q);
                if !hit { return false; }
            }
            true
        }
        LogRef::Silent(g_idx, o_idx) | LogRef::Manual(g_idx, o_idx) => {
            let g = &snap.grouped[g_idx as usize];
            let o = &g.occurrences[o_idx as usize];
            if !matches_project(&o.project_root, &o.project_name, pf, repo_memo, canon_memo, proj_hit_memo) { return false; }
            if let Some(vf) = pf.ver_opt && !version_matches(o.aice_version.as_deref(), vf) { return false; }
            if let Some(s) = pf.surface_opt && !o.surface.eq_ignore_ascii_case(s) { return false; }
            if let Some(op) = pf.op_opt && !o.operation.eq_ignore_ascii_case(op) { return false; }
            if let Some(c) = pf.cat_opt && !cat_matches(&g.category, c) { return false; }
            if let Some(ref fp) = pf.fp_opt && g.fingerprint != *fp { return false; }
            if let Some(ref st) = pf.status_opt {
                let ps = status_by_fp.get(g.fingerprint.as_str()).copied().unwrap_or(ProblemStatus::Open);
                let ok = match st.as_str() {
                    "open" => ps == ProblemStatus::Open,
                    "solved" => ps == ProblemStatus::Solved,
                    _ => false,
                };
                if !ok { return false; }
            }
            if let Some(ref q) = pf.q_lower {
                let hit = contains_ci(&o.message, q) || contains_ci(&o.file_path, q)
                    || contains_ci(&o.operation, q) || contains_ci(&g.category, q)
                    || contains_ci(&g.fingerprint, q) || contains_ci(&g.title, q)
                    || contains_ci(&o.project_root, q) || contains_ci(&o.surface, q) || contains_ci(&o.agent, q);
                if !hit { return false; }
            }
            true
        }
        LogRef::Gain(i) => {
            let ev = &snap.gains_events[i as usize];
            if pf.fp_opt.is_some() { return false; }
            if !matches_project(&ev.project_root, &ev.project_name, pf, repo_memo, canon_memo, proj_hit_memo) { return false; }
            if let Some(vf) = pf.ver_opt && !version_matches(ev.aice_version.as_deref(), vf) { return false; }
            if let Some(s) = pf.surface_opt && !ev.surface.eq_ignore_ascii_case(s) { return false; }
            if let Some(op) = pf.op_opt && !ev.operation.eq_ignore_ascii_case(op) { return false; }
            let cat = if ev.is_cli_error() { "cli_error" } else if ev.is_write { "write" } else if ev.is_search_mode { "search" } else { "read" };
            if let Some(c) = pf.cat_opt && !cat_matches(cat, c) && !cat_matches(&ev.language, c) { return false; }
            if let Some(ref st) = pf.status_opt {
                let rs = ev.realistic_saved();
                let ok = match st.as_str() {
                    "error" => ev.is_cli_error(),
                    "ok" => !ev.is_cli_error(),
                    "win" => !ev.is_cli_error() && rs > 0,
                    "neutral" => !ev.is_cli_error() && rs == 0,
                    "loss" => !ev.is_cli_error() && rs < 0,
                    "truncated" => ev.is_truncated(),
                    _ => false,
                };
                if !ok { return false; }
            }
            if let Some(ref q) = pf.q_lower {
                let hit = contains_ci(&ev.file_path, q) || contains_ci(&ev.operation, q)
                    || contains_ci(&ev.language, q) || contains_ci(&ev.project_root, q)
                    || contains_ci(&ev.surface, q) || contains_ci(&ev.agent, q)
                    || ev.read_flags.iter().any(|fl| contains_ci(fl, q))
                    || ev.multi_files.iter().any(|mf| contains_ci(mf, q));
                if !hit { return false; }
            }
            true
        }
        LogRef::Routing(i) => {
            let r = &snap.routing_events[i as usize];
            let ver = snap.routing_versions.get(i as usize).and_then(|v| v.as_deref());
            if pf.fp_opt.is_some() { return false; }
            if !matches_project(&r.project_root, &r.project_name, pf, repo_memo, canon_memo, proj_hit_memo) { return false; }
            if let Some(vf) = pf.ver_opt && !version_matches(ver, vf) { return false; }
            if let Some(s) = pf.surface_opt && !r.surface.eq_ignore_ascii_case(s) { return false; }
            if let Some(op) = pf.op_opt && !r.routing.eq_ignore_ascii_case(op) && !r.tool.eq_ignore_ascii_case(op) { return false; }
            let reason = if r.reason.is_empty() { r.routing.as_str() } else { r.reason.as_str() };
            if let Some(c) = pf.cat_opt && !cat_matches(reason, c) && !cat_matches(&r.routing, c) { return false; }
            if let Some(ref st) = pf.status_opt {
                let exp_bypass = r.routing == "fallback" && is_expected_bypass_reason(&r.reason);
                let ok = match st.as_str() {
                    "blocked" => r.routing == "hook_blocked",
                    "fallback" => r.routing == "fallback" && !exp_bypass,
                    "bypass" => exp_bypass,
                    "ok" => matches!(r.routing.as_str(), "direct" | "hook_routed"),
                    _ => false,
                };
                if !ok { return false; }
            }
            if let Some(ref q) = pf.q_lower {
                let hit = contains_ci(&r.target, q) || contains_ci(&r.reason, q)
                    || contains_ci(&r.routing, q) || contains_ci(&r.tool, q)
                    || contains_ci(&r.project_root, q) || contains_ci(&r.surface, q) || contains_ci(&r.agent, q);
                if !hit { return false; }
            }
            true
        }
    }
}
