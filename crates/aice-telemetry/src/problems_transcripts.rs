use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::analyze_transcript_db::extract_agy_uuid_from_path;
use crate::analyze_transcript_scan::{
    TranscriptSource, collect_dir_transcripts, default_transcript_sources, discover_transcript_files,
};
use crate::env::{is_ephemeral_path, std_env};
use crate::patterns::RawProblemEvent;
use crate::patterns_transcript::{CachedTranscriptPatterns, parse_transcript_patterns};
use crate::problems_dedup::dedup_forked_transcript_events;
use crate::problems_query::compute_session_anomalies;
use crate::problems_types::{ProblemKind, ProblemOccurrence, SessionAnomaly};
use crate::worktree_resolve::resolve_swarm_worktree_from_db;

pub(crate) const MAX_DEFAULT_LIVE_TRANSCRIPTS: usize = 500;
const RECENT_RESERVE_WINDOW: Duration = Duration::from_secs(30 * 86_400);

fn recent_secondary_reserve(src: TranscriptSource, cap: usize) -> usize {
    match src {
        TranscriptSource::AntigravityCli => 0, // Primary source wins naturally via global recency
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

    // Pass 1: Small bounded reserve ONLY for recently active secondary sources (<= 30 days old).
    // Stale 3-5 month old zero-AICE Claude/Codex transcripts get 0 reserved slots and compete purely by recency.
    let mut selected: Vec<(Option<SystemTime>, PathBuf)> = Vec::with_capacity(cap);
    let mut pool: Vec<(Option<SystemTime>, PathBuf)> = Vec::new();
    for (src, list) in by_source {
        let reserve = recent_secondary_reserve(src, cap);
        let mut reserved_used = 0usize;
        for item in list {
            let is_recent = match (item.0, cutoff) {
                (Some(mt), Some(cut)) => mt >= cut,
                _ => false,
            };
            if reserve > 0 && is_recent && reserved_used < reserve && selected.len() < cap {
                selected.push(item);
                reserved_used += 1;
            } else {
                pool.push(item);
            }
        }
    }

    // Pass 2: Fill all remaining slots strictly newest-first across all sources.
    if selected.len() < cap {
        pool.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let remain = cap - selected.len();
        selected.extend(pool.into_iter().take(remain));
    }
    selected.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    selected.truncate(cap);
    (
        selected.into_iter().map(|(_, p)| p).collect(),
        ephemeral_skipped,
        total_real_found,
    )
}

pub(crate) struct TranscriptLoadResult {
    pub raw_events: Vec<RawProblemEvent>,
    pub anomalies: Vec<SessionAnomaly>,
    pub observed_roots: Vec<String>,
    pub real_scanned: usize,
    pub total_real_found: usize,
    pub ephemeral_skipped: usize,
}

pub(crate) fn load_and_parse_transcripts(
    cache_map: &mut BTreeMap<PathBuf, CachedTranscriptPatterns>,
    transcripts_dir: Option<&Path>,
    db_workspaces: &BTreeMap<String, Vec<String>>,
    stamp_fn: impl Fn(&Path) -> Option<(u128, u64)>,
) -> TranscriptLoadResult {
    let explicit_mode = transcripts_dir.is_some() || std_env("AICE_TRANSCRIPTS_DIR").is_some();
    let (files, mut ephemeral_skipped, mut total_real_found) = if explicit_mode {
        let f = discover_transcript_files(transcripts_dir);
        let n = f.len();
        (f, 0usize, n)
    } else {
        select_live_transcripts_with_total(
            &default_transcript_sources(),
            db_workspaces,
            MAX_DEFAULT_LIVE_TRANSCRIPTS,
        )
    };

    let mut keep = BTreeMap::new();
    let mut raw_events = Vec::new();
    let mut candidates = Vec::new();
    let mut observed_roots_set = BTreeSet::new();
    let mut real_scanned = 0usize;

    for path in files {
        let Some((mtime_ns, byte_len)) = stamp_fn(&path) else { continue };
        let parsed = match cache_map.get(&path) {
            Some(ex) if ex.mtime_ns == mtime_ns && ex.byte_len == byte_len => ex.clone(),
            _ => match parse_transcript_patterns(&path, mtime_ns, byte_len, db_workspaces) {
                Some(p) => p,
                None => continue,
            },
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
        if !parsed.project_root.is_empty() {
            observed_roots_set.insert(parsed.project_root.clone());
        }
        raw_events.extend(parsed.events.iter().cloned());
        if let Some(ref c) = parsed.anomaly_candidate {
            candidates.push(c.clone());
        }
        keep.insert(path, parsed);
    }
    *cache_map = keep;

    raw_events = dedup_forked_transcript_events(raw_events);

    let flagged = compute_session_anomalies(candidates);
    let mut anomalies = Vec::with_capacity(flagged.len());
    for (a, last_ts_ms) in flagged {
        let name = Path::new(&a.project_root)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("root")
            .to_string();
        raw_events.push(RawProblemEvent {
            fingerprint: "pat:session_anomaly".to_string(),
            title: "Outlier session anomaly (top 5% turns/reads per file)".to_string(),
            category: "session_anomaly".to_string(),
            kind: ProblemKind::SilentPattern,
            occurrence: ProblemOccurrence {
                timestamp_ms: last_ts_ms,
                project_root: a.project_root.clone(),
                project_name: name,
                file_path: a.session_id.clone(),
                operation: "session".to_string(),
                surface: "transcript".to_string(),
                agent: "transcript".to_string(),
                aice_version: None,
                wasted_tokens: a.extra_read_turns * 200,
                extra_turns: a.extra_read_turns,
                message: format!(
                    "Session {} used {:.1} turns/file ({} turns, {} files, {:.1} reads/file)",
                    a.session_id, a.turns_per_file, a.turns, a.files_touched, a.reads_per_file
                ),
                turn_replay: Vec::new(),
            },
        });
        anomalies.push(a);
    }

    TranscriptLoadResult {
        raw_events,
        anomalies,
        observed_roots: observed_roots_set.into_iter().collect(),
        real_scanned,
        total_real_found: total_real_found.max(real_scanned),
        ephemeral_skipped,
    }
}
