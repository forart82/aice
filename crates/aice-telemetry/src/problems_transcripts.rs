use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::analyze_transcript_db::extract_agy_uuid_from_path;
use crate::analyze_transcript_scan::{
    TranscriptSource, collect_dir_transcripts, default_transcript_sources, discover_transcript_files,
};
use crate::env::{is_ephemeral_path, std_env};
use crate::patterns::RawProblemEvent;
use crate::patterns_transcript::CachedTranscriptPatterns;
use crate::problems_cache::{CentralTelemetryCache, file_stamp};
use crate::problems_dedup::dedup_forked_transcript_events;
use crate::problems_query::compute_session_anomalies;
use crate::problems_types::SessionAnomaly;
use crate::transcript_index::{
    load_transcript_index, parse_transcript_with_prefilter, save_transcript_index,
};
use crate::worktree_resolve::resolve_swarm_worktree_from_db;

/// Max cache-miss transcripts parsed synchronously on startup; cached entries are NEVER capped!
pub const SYNC_STARTUP_MISS_BUDGET: usize = 500;
pub const BACKFILL_CHUNK_SIZE: usize = 250;
const RECENT_RESERVE_WINDOW: Duration = Duration::from_secs(30 * 86_400);

fn recent_secondary_reserve(src: TranscriptSource, cap: usize) -> usize {
    match src {
        TranscriptSource::AntigravityCli => 0,
        TranscriptSource::ClaudeCode | TranscriptSource::Codex | TranscriptSource::AntigravityIde => {
            ((cap * 5) / 100).max(1)
        }
        TranscriptSource::Explicit => cap,
    }
}

fn is_ephemeral_claude_encoded_dir(path: &Path) -> bool {
    path.ancestors().skip(1).take(3).any(|anc| {
        let Some(name) = anc.file_name().and_then(|s| s.to_str()) else { return false };
        if !name.starts_with('-') {
            return false;
        }
        let lower = name.to_ascii_lowercase();
        lower.starts_with("-tmp-")
            || lower.starts_with("-private-tmp-")
            || lower.starts_with("-var-tmp-")
            || lower.contains("-aice-bench-")
            || lower.contains("-aice-stress-arena")
            || lower.contains("-stress-arena")
            || lower.contains("-worktrees-")
            || lower.contains("-swarm-")
    })
}

fn is_pre_filtered_ephemeral(
    src: TranscriptSource,
    path: &Path,
    db_workspaces: &BTreeMap<String, Vec<String>>,
) -> bool {
    if src == TranscriptSource::Explicit {
        return false;
    }
    if matches!(src, TranscriptSource::AntigravityCli | TranscriptSource::AntigravityIde)
        && let Some(uuid) = extract_agy_uuid_from_path(path)
        && let Some(uris) = db_workspaces.get(&uuid)
        && !uris.is_empty()
        && uris.iter().all(|u| {
            resolve_swarm_worktree_from_db(u, db_workspaces).is_none()
                && is_ephemeral_path(Path::new(u))
        })
    {
        return true;
    }
    if src == TranscriptSource::ClaudeCode && is_ephemeral_claude_encoded_dir(path) {
        return true;
    }
    false
}

pub fn select_live_transcripts_from_sources(
    sources: &[(TranscriptSource, PathBuf)],
    db_workspaces: &BTreeMap<String, Vec<String>>,
    cap: usize,
) -> (Vec<PathBuf>, usize) {
    let (selected, ephemeral_skipped, _total_real) =
        select_live_transcripts_with_total(sources, db_workspaces, cap);
    (selected, ephemeral_skipped)
}

pub(crate) fn select_live_transcripts_with_total(
    sources: &[(TranscriptSource, PathBuf)],
    db_workspaces: &BTreeMap<String, Vec<String>>,
    cap: usize,
) -> (Vec<PathBuf>, usize, usize) {
    let mut by_source: BTreeMap<TranscriptSource, Vec<(Option<SystemTime>, PathBuf)>> = BTreeMap::new();
    let mut ephemeral_skipped = 0usize;
    let mut seen_all = BTreeSet::new();
    let mut newest_mtime: Option<SystemTime> = None;

    for (src, dir) in sources {
        if !dir.is_dir() {
            continue;
        }
        let mut items = Vec::new();
        collect_dir_transcripts(dir, &mut items);
        let entry = by_source.entry(*src).or_default();
        for (mtime, p) in items {
            if !seen_all.insert(p.clone()) {
                continue;
            }
            if is_pre_filtered_ephemeral(*src, &p, db_workspaces) {
                ephemeral_skipped += 1;
                continue;
            }
            if let Some(mt) = mtime && newest_mtime.is_none_or(|cur| mt > cur) {
                newest_mtime = Some(mt);
            }
            entry.push((mtime, p));
        }
    }

    let total_real_found: usize = by_source.values().map(Vec::len).sum();
    let cutoff = newest_mtime.and_then(|mt| mt.checked_sub(RECENT_RESERVE_WINDOW));

    for list in by_source.values_mut() {
        list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    }

    let eff_cap = cap.min(total_real_found);
    let mut selected: Vec<(Option<SystemTime>, PathBuf)> = Vec::with_capacity(eff_cap);
    let mut pool: Vec<(Option<SystemTime>, PathBuf)> = Vec::new();
    for (src, list) in by_source {
        let reserve = recent_secondary_reserve(src, eff_cap);
        let mut reserved_used = 0usize;
        for item in list {
            let is_recent = match (item.0, cutoff) {
                (Some(mt), Some(cut)) => mt >= cut,
                _ => false,
            };
            if reserve > 0 && is_recent && reserved_used < reserve && selected.len() < eff_cap {
                selected.push(item);
                reserved_used += 1;
            } else {
                pool.push(item);
            }
        }
    }

    if selected.len() < eff_cap {
        pool.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let remain = eff_cap - selected.len();
        selected.extend(pool.into_iter().take(remain));
    }
    selected.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    selected.truncate(eff_cap);
    (
        selected.into_iter().map(|(_, p)| p).collect(),
        ephemeral_skipped,
        total_real_found,
    )
}

pub(crate) struct TranscriptLoadResult {
    pub raw_events: Vec<RawProblemEvent>,
    pub anomalies: Vec<SessionAnomaly>,
    pub cleared_splices: Vec<(u64, String, String)>,
    pub observed_roots: Vec<String>,
    pub real_scanned: usize,
    pub total_real_found: usize,
    pub pending_backfill: usize,
    pub ephemeral_skipped: usize,
    pub oldest_scanned_transcript_ms: u64,
    pub index_dirty: bool,
    pub index_mode: String,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn load_and_parse_transcripts_budgeted(
    cache_map: &mut BTreeMap<PathBuf, CachedTranscriptPatterns>,
    transcripts_dir: Option<&Path>,
    custom_sources: Option<&[(TranscriptSource, PathBuf)]>,
    db_workspaces: &BTreeMap<String, Vec<String>>,
    miss_budget: usize,
    stamp_fn: impl Fn(&Path) -> Option<(u128, u64)>,
) -> TranscriptLoadResult {
    let explicit_mode = custom_sources.is_none()
        && (transcripts_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some());
    let (files, mut ephemeral_skipped, mut total_real_found) = if explicit_mode {
        let f = discover_transcript_files(transcripts_dir);
        let n = f.len();
        (f, 0usize, n)
    } else {
        let default_src;
        let srcs = match custom_sources {
            Some(s) => s,
            None => {
                default_src = default_transcript_sources();
                &default_src
            }
        };
        select_live_transcripts_with_total(srcs, db_workspaces, usize::MAX)
    };

    let eff_budget = if explicit_mode { usize::MAX } else { miss_budget };
    let mut keep = BTreeMap::new();
    let mut raw_events = Vec::new();
    let mut candidates = Vec::new();
    let mut cleared_splices = Vec::new();
    let mut observed_roots_set = BTreeSet::new();
    let (mut real_scanned, mut pending_backfill, mut misses_parsed) = (0usize, 0usize, 0usize);
    let mut oldest_tr_ms = u64::MAX;
    let mut index_dirty = false;

    for path in files {
        let Some((mtime_ns, byte_len)) = stamp_fn(&path) else { continue };
        let parsed = match cache_map.get(&path) {
            Some(ex) if ex.mtime_ns == mtime_ns && ex.byte_len == byte_len => ex.clone(),
            _ => {
                if misses_parsed >= eff_budget {
                    pending_backfill += 1;
                    continue;
                }
                misses_parsed += 1;
                match parse_transcript_with_prefilter(&path, mtime_ns, byte_len, db_workspaces) {
                    Some(p) => {
                        index_dirty = true;
                        p
                    }
                    None => continue,
                }
            }
        };
        let is_post_ephem = !explicit_mode
            && !parsed.project_root.is_empty()
            && is_ephemeral_path(Path::new(&parsed.project_root));
        if is_post_ephem {
            ephemeral_skipped += 1;
            total_real_found = total_real_found.saturating_sub(1);
            keep.insert(path, parsed);
            continue;
        }
        real_scanned += 1;
        if parsed.min_ts_ms > 0 { oldest_tr_ms = oldest_tr_ms.min(parsed.min_ts_ms); }
        if !parsed.project_root.is_empty() { observed_roots_set.insert(parsed.project_root.clone()); }
        raw_events.extend(parsed.events.iter().cloned());
        for (cts, cf) in &parsed.cleared_splices {
            cleared_splices.push((*cts, parsed.project_root.clone(), cf.clone()));
        }
        if let Some(ref c) = parsed.anomaly_candidate { candidates.push(c.clone()); }
        keep.insert(path, parsed);
    }
    if keep.len() != cache_map.len() { index_dirty = true; }
    *cache_map = keep;
    raw_events = dedup_forked_transcript_events(raw_events);
    let anomalies: Vec<SessionAnomaly> = compute_session_anomalies(candidates).into_iter().map(|(a, _)| a).collect();

    TranscriptLoadResult {
        raw_events, anomalies, cleared_splices, observed_roots: observed_roots_set.into_iter().collect(),
        real_scanned, total_real_found: total_real_found.max(real_scanned + pending_backfill),
        pending_backfill, ephemeral_skipped,
        oldest_scanned_transcript_ms: if oldest_tr_ms == u64::MAX { 0 } else { oldest_tr_ms },
        index_dirty, index_mode: if explicit_mode { "explicit".into() } else { "full_incremental".into() },
    }
}

/// Public deterministic helper for chunked incremental transcript index persistence & backfill
/// against caller-supplied sources and index path (also powers integration TDD proof).
pub fn backfill_transcripts_from_sources(
    cache: &mut CentralTelemetryCache,
    index_path: &Path,
    sources: &[(TranscriptSource, PathBuf)],
    miss_budget: usize,
) -> Result<(usize, usize, usize), String> {
    if !cache.transcript_index_loaded {
        cache.transcripts = load_transcript_index(index_path);
        cache.transcript_index_loaded = true;
    }
    let res = load_and_parse_transcripts_budgeted(
        &mut cache.transcripts,
        None,
        Some(sources),
        &cache.db_workspaces,
        miss_budget,
        |p| file_stamp(p).map(|s| (s.mtime_ns, s.byte_len)),
    );
    if res.index_dirty {
        save_transcript_index(index_path, &cache.transcripts)
            .map_err(|e| format!("failed saving transcript index: {e}"))?;
    }
    Ok((res.real_scanned, res.total_real_found, res.pending_backfill))
}
