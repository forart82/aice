use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::env::is_raw_or_canon_ephemeral;
use crate::error_log::{TelemetryErrorEvent, is_benign_non_error_message};
use crate::error_norm::{fingerprint_error, problem_id_from_fingerprint};
use crate::logs_types::{EphemeralExcludedCounts, LogIndexEntry, LogRef};
use crate::problems::GroupedProblem;
use crate::problems_types::ProblemKind;
use crate::project_filter::normalize_root;
use crate::project_rollup::canonical_repo_root;
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;

#[derive(Debug, Clone)]
pub(crate) struct ErrorLogMeta {
    pub problem_id: String,
    pub fingerprint: String,
    pub category: String,
    pub title: String,
    pub benign: bool,
}

pub(crate) struct BuiltLogIndex {
    pub entries: Vec<LogIndexEntry>,
    pub error_meta: Vec<ErrorLogMeta>,
    pub benign_error_rows: usize,
    pub ephemeral_excluded: EphemeralExcludedCounts,
}

pub(crate) fn build_log_index(
    errors: &[TelemetryErrorEvent],
    gains: &[TelemetryEvent],
    routing: &[RoutingEvent],
    grouped: &[GroupedProblem],
    known_roots: &BTreeSet<String>,
    ephemeral_transcripts: usize,
) -> BuiltLogIndex {
    let mut repo_memo: HashMap<String, String> = HashMap::new();
    let mut eph_memo: HashMap<String, bool> = HashMap::new();
    let mut eph_projects: HashSet<String> = HashSet::new();

    let mut check_eph = |raw: &str| -> bool {
        if raw.is_empty() || raw.starts_with('<') {
            return false;
        }
        if let Some(&cached) = eph_memo.get(raw) {
            return cached;
        }
        let canon = canonical_repo_root(raw, Some(known_roots), &mut repo_memo);
        let is_eph = is_raw_or_canon_ephemeral(raw, &canon);
        if is_eph {
            eph_projects.insert(normalize_root(raw));
        }
        eph_memo.insert(raw.to_string(), is_eph);
        is_eph
    };

    let silent_and_manual_cap: usize = grouped
        .iter()
        .filter(|g| g.kind != ProblemKind::Error)
        .map(|g| g.occurrences.len())
        .sum();
    let mut entries =
        Vec::with_capacity(errors.len() + gains.len() + routing.len() + silent_and_manual_cap);
    let mut error_meta = Vec::with_capacity(errors.len());
    let mut benign_error_rows = 0usize;
    let mut eph_excl = EphemeralExcludedCounts {
        transcripts: ephemeral_transcripts,
        ..EphemeralExcludedCounts::default()
    };

    for (idx, err) in errors.iter().enumerate() {
        let benign = is_benign_non_error_message(&err.error_message);
        if benign {
            benign_error_rows += 1;
        }
        let (fp, cat, title) = if err
            .error_message
            .to_ascii_lowercase()
            .contains("aice is disabled for this project")
        {
            (
                "pat:disabled_project_turn1_trap".to_string(),
                "disabled_project_turn1_trap".to_string(),
                "Turn-1 aice_read/aice_splice rejected on disabled project".to_string(),
            )
        } else {
            fingerprint_error(&err.operation, &err.error_message)
        };
        let pid = problem_id_from_fingerprint(&fp);
        error_meta.push(ErrorLogMeta {
            problem_id: pid,
            fingerprint: fp,
            category: cat,
            title,
            benign,
        });
        let is_eph = check_eph(&err.project_root);
        if is_eph {
            eph_excl.errors += 1;
            eph_excl.total += 1;
        }
        entries.push(LogIndexEntry {
            timestamp_ms: err.timestamp_ms,
            log_ref: LogRef::Error(idx as u32),
            is_ephemeral: is_eph,
        });
    }

    for (g_idx, g) in grouped.iter().enumerate() {
        match g.kind {
            ProblemKind::Error => continue,
            ProblemKind::SilentPattern => {
                for (o_idx, occ) in g.occurrences.iter().enumerate() {
                    let is_eph = check_eph(&occ.project_root);
                    if is_eph {
                        eph_excl.silent += 1;
                        eph_excl.total += 1;
                    }
                    entries.push(LogIndexEntry {
                        timestamp_ms: occ.timestamp_ms,
                        log_ref: LogRef::Silent(g_idx as u32, o_idx as u32),
                        is_ephemeral: is_eph,
                    });
                }
            }
            ProblemKind::Manual => {
                for (o_idx, occ) in g.occurrences.iter().enumerate() {
                    let is_eph = check_eph(&occ.project_root);
                    if is_eph {
                        eph_excl.manual += 1;
                        eph_excl.total += 1;
                    }
                    entries.push(LogIndexEntry {
                        timestamp_ms: occ.timestamp_ms,
                        log_ref: LogRef::Manual(g_idx as u32, o_idx as u32),
                        is_ephemeral: is_eph,
                    });
                }
            }
        }
    }

    for (idx, ev) in gains.iter().enumerate() {
        let is_eph = check_eph(&ev.project_root);
        if is_eph {
            eph_excl.gains += 1;
            eph_excl.total += 1;
        }
        entries.push(LogIndexEntry {
            timestamp_ms: ev.timestamp_ms,
            log_ref: LogRef::Gain(idx as u32),
            is_ephemeral: is_eph,
        });
    }

    for (idx, rev) in routing.iter().enumerate() {
        let is_eph = check_eph(&rev.project_root);
        if is_eph {
            eph_excl.routing += 1;
            eph_excl.total += 1;
        }
        entries.push(LogIndexEntry {
            timestamp_ms: rev.timestamp_ms,
            log_ref: LogRef::Routing(idx as u32),
            is_ephemeral: is_eph,
        });
    }

    eph_excl.projects = eph_projects.len();

    entries.sort_by(|a, b| {
        b.timestamp_ms
            .cmp(&a.timestamp_ms)
            .then_with(|| ref_sort_key(b.log_ref).cmp(&ref_sort_key(a.log_ref)))
    });

    BuiltLogIndex {
        entries,
        error_meta,
        benign_error_rows,
        ephemeral_excluded: eph_excl,
    }
}

fn ref_sort_key(r: LogRef) -> (u8, u32, u32) {
    match r {
        LogRef::Error(i) => (4, i, 0),
        LogRef::Manual(g, o) => (3, g, o),
        LogRef::Silent(g, o) => (2, g, o),
        LogRef::Routing(i) => (1, i, 0),
        LogRef::Gain(i) => (0, i, 0),
    }
}

pub(crate) fn canonical_display_root(
    raw: &str,
    is_ephemeral: bool,
    known_roots: Option<&BTreeSet<String>>,
    memo: &mut HashMap<String, String>,
) -> (String, String) {
    if raw.is_empty() {
        return (String::new(), "root".to_string());
    }
    let display_root = if is_ephemeral || raw.starts_with('<') {
        normalize_root(raw)
    } else {
        canonical_repo_root(raw, known_roots, memo)
    };
    let name = Path::new(&display_root)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("root")
        .to_string();
    (display_root, name)
}
