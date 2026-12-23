use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::error_norm::{compare_semver, problem_id_from_fingerprint};
use crate::ledger::update_atomic_json_locked;
use crate::problems_types::{ManualProblemInput, ProblemStatePatch, ProblemStatus};
use crate::time_hash::{current_epoch_ms, sha256_hex};
pub(crate) use crate::triage_codec::{
    parse_problems_state_json, project_name_of, serialize_problems_state,
};

pub(crate) const STATE_FILE_VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredProblemState {
    pub status: ProblemStatus,
    pub solved_at_ms: Option<u64>,
    pub fixed_in_version: Option<String>,
    pub fixed_commit: Option<String>,
    pub resolution_note: Option<String>,
    pub regression_count: usize,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ManualProblemRecord {
    pub id: String,
    pub fingerprint: String,
    pub title: String,
    pub project_root: String,
    pub project_name: String,
    pub category: String,
    pub description: String,
    pub file_path: String,
    pub operation: String,
    pub surface: String,
    pub created_at_ms: u64,
    pub aice_version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProblemsStateFile {
    pub states: BTreeMap<String, StoredProblemState>,
    pub manual: Vec<ManualProblemRecord>,
}

pub(crate) fn load_problems_state_lenient(path: &Path) -> (ProblemsStateFile, bool) {
    match load_problems_state(path) {
        Ok(st) => (st, false),
        Err(_) => (ProblemsStateFile::default(), true),
    }
}

pub(crate) fn load_problems_state(path: &Path) -> Result<ProblemsStateFile, String> {
    if !path.is_file() {
        return Ok(ProblemsStateFile::default());
    }
    let mut raw = String::new();
    File::open(path)
        .and_then(|mut f| f.read_to_string(&mut raw))
        .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
    parse_problems_state_json(&raw)
}

pub(crate) fn apply_state_patch_locked(
    state_path: &Path,
    fingerprint: &str,
    patch: &ProblemStatePatch,
    observed_max_ts_ms: u64,
    now_ms: u64,
) -> Result<StoredProblemState, String> {
    update_atomic_json_locked(state_path, |existing| {
        let mut st = match existing {
            Some(raw) => parse_problems_state_json(raw)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
            None => ProblemsStateFile::default(),
        };
        let prev = st.states.get(fingerprint).cloned();
        let next_status = patch
            .status
            .or_else(|| prev.as_ref().map(|p| p.status))
            .unwrap_or(ProblemStatus::Open);
        let solved_at_ms = match next_status {
            ProblemStatus::Solved => Some(
                prev.as_ref()
                    .filter(|p| p.status == ProblemStatus::Solved && patch.status.is_none())
                    .and_then(|p| p.solved_at_ms)
                    .unwrap_or_else(|| now_ms.max(observed_max_ts_ms)),
            ),
            ProblemStatus::Open => None,
        };
        let rec = StoredProblemState {
            status: next_status,
            solved_at_ms,
            fixed_in_version: patch
                .fixed_in_version
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    (next_status == ProblemStatus::Solved)
                        .then(|| prev.as_ref().and_then(|p| p.fixed_in_version.clone()))
                        .flatten()
                })
                .or_else(|| (next_status == ProblemStatus::Solved).then(|| env!("CARGO_PKG_VERSION").to_string())),
            fixed_commit: patch
                .fixed_commit
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| prev.as_ref().and_then(|p| p.fixed_commit.clone())),
            resolution_note: patch
                .resolution_note
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| prev.as_ref().and_then(|p| p.resolution_note.clone())),
            regression_count: prev.as_ref().map_or(0, |p| p.regression_count),
            updated_at_ms: now_ms,
        };
        st.states.insert(fingerprint.to_string(), rec.clone());
        Ok((serialize_problems_state(&st), rec))
    })
    .map_err(|e| format!("failed updating problems_state.json: {e}"))
}

pub(crate) fn apply_bulk_solve_locked(
    state_path: &Path,
    targets: &[(String, u64)],
    fixed_in_version: &str,
    resolution_note: Option<&str>,
    now_ms: u64,
) -> Result<usize, String> {
    if targets.is_empty() {
        return Ok(0);
    }
    let clean_ver = fixed_in_version.trim().trim_start_matches(['v', 'V']).to_string();
    let clean_note = resolution_note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    update_atomic_json_locked(state_path, |existing| {
        let mut st = match existing {
            Some(raw) => parse_problems_state_json(raw)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
            None => ProblemsStateFile::default(),
        };
        let mut count = 0usize;
        for (fp, max_ts) in targets {
            let prev = st.states.get(fp).cloned();
            let rec = StoredProblemState {
                status: ProblemStatus::Solved,
                solved_at_ms: Some(now_ms.max(*max_ts)),
                fixed_in_version: Some(clean_ver.clone()),
                fixed_commit: prev.as_ref().and_then(|p| p.fixed_commit.clone()),
                resolution_note: clean_note
                    .clone()
                    .or_else(|| prev.as_ref().and_then(|p| p.resolution_note.clone()))
                    .or_else(|| Some(format!("Bulk-solved historical pre-{clean_ver} problem"))),
                regression_count: prev.as_ref().map_or(0, |p| p.regression_count),
                updated_at_ms: now_ms,
            };
            st.states.insert(fp.clone(), rec);
            count += 1;
        }
        Ok((serialize_problems_state(&st), count))
    })
    .map_err(|e| format!("failed bulk-solving problems_state.json: {e}"))
}

pub(crate) fn insert_manual_problem_locked(
    state_path: &Path,
    input: &ManualProblemInput,
) -> Result<ManualProblemRecord, String> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err("manual problem title cannot be empty".to_string());
    }
    let now_ms = current_epoch_ms();
    let project_root = input.project_root.trim().to_string();
    let project_name = project_name_of(&project_root);
    let seed = format!("{now_ms}|{project_root}|{title}|{}", input.description.as_deref().unwrap_or(""));
    let digest = sha256_hex(seed.as_bytes());
    let fingerprint = format!("manual:{}", &digest[..12]);
    let rec = ManualProblemRecord {
        id: problem_id_from_fingerprint(&fingerprint),
        fingerprint,
        title: title.chars().take(240).collect(),
        project_root,
        project_name,
        category: clean_or_default(input.category.as_deref(), "Manual report", 64),
        description: clean_or_default(input.description.as_deref(), title, 16_384),
        file_path: clean_or_default(input.file_path.as_deref(), "<manual>", 240),
        operation: clean_or_default(input.operation.as_deref(), "manual", 48),
        surface: clean_or_default(input.surface.as_deref(), "manual", 32),
        created_at_ms: now_ms,
        aice_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    update_atomic_json_locked(state_path, |existing| {
        let mut st = match existing {
            Some(raw) => parse_problems_state_json(raw)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
            None => ProblemsStateFile::default(),
        };
        st.manual.push(rec.clone());
        Ok((serialize_problems_state(&st), rec.clone()))
    })
    .map_err(|e| format!("failed saving manual problem: {e}"))
}

pub(crate) fn count_regression_events<'a>(
    stored: &StoredProblemState,
    events: impl Iterator<Item = (u64, Option<&'a str>)>,
) -> usize {
    if stored.status != ProblemStatus::Solved {
        return 0;
    }
    let solved_at = stored.solved_at_ms.unwrap_or(0);
    let mut hits = 0usize;
    for (ts_ms, ver) in events {
        let newer_ts = solved_at > 0 && ts_ms > solved_at;
        let newer_ver = match (ver, stored.fixed_in_version.as_deref()) {
            (Some(ev_v), Some(fix_v)) => {
                compare_semver(ev_v, fix_v) == Some(std::cmp::Ordering::Greater)
            }
            _ => false,
        };
        if newer_ts || newer_ver {
            hits += 1;
        }
    }
    hits
}

fn clean_or_default(raw: Option<&str>, fallback: &str, max_chars: usize) -> String {
    let s = raw.map(str::trim).filter(|v| !v.is_empty()).unwrap_or(fallback);
    s.chars().take(max_chars).collect()
}
