use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::analyze_transcript_db::extract_agy_uuid_from_path;
use crate::ledger::{stream_jsonl_lines, write_atomic_locked};
use crate::patterns_transcript::{CachedTranscriptPatterns, parse_transcript_patterns};
use crate::project_rollup::canonical_repo_root_standalone;
use crate::transcript_index_codec::{decode_index_line, encode_index_line};
use crate::worktree_resolve::resolve_swarm_worktree_from_db;

pub(crate) const TRANSCRIPT_INDEX_FILENAME: &str = "transcript_index.v1.jsonl";
const PREFILTER_CHUNK_BYTES: usize = 64 * 1024;
const PREFILTER_OVERLAP_BYTES: usize = 32;

const SIGNAL_NEEDLES: [&[u8]; 8] = [
    b"aice",
    b"hook_blocked",
    b"pre-tool hook",
    b"swarm_worker",
    b"read_board",
    b"recorded on the board as #",
    b"one agent in a swarm",
    b"you are a subagent",
];

/// Lossless 64 KiB streaming ASCII case-insensitive byte prefilter with 32-byte overlap carry.
/// Returns `true` if the transcript contains ANY AICE, hook-denial, or swarm signal, so
/// zero-AICE / non-swarm pre-AICE transcripts short-circuit without JSON parsing or RAM spikes.
pub(crate) fn file_contains_aice_signal(path: &Path) -> bool {
    let path_l = path.to_string_lossy().to_ascii_lowercase();
    if path_l.contains("swarm-") || path_l.contains("/worktrees/") {
        return true;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; PREFILTER_CHUNK_BYTES + PREFILTER_OVERLAP_BYTES];
    let mut carry = 0usize;
    loop {
        let Ok(n) = file.read(&mut buf[carry..carry + PREFILTER_CHUNK_BYTES]) else {
            return false;
        };
        if n == 0 {
            break;
        }
        let end = carry + n;
        for b in &mut buf[carry..end] {
            b.make_ascii_lowercase();
        }
        let slice = &buf[..end];
        if SIGNAL_NEEDLES.iter().any(|needle| contains_subslice(slice, needle)) {
            return true;
        }
        let keep = end.min(PREFILTER_OVERLAP_BYTES);
        buf.copy_within(end - keep..end, 0);
        carry = keep;
    }
    false
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    let first = needle[0];
    let limit = haystack.len() - needle.len();
    let mut i = 0usize;
    while i <= limit {
        if haystack[i] == first && &haystack[i..i + needle.len()] == needle {
            return true;
        }
        i += 1;
    }
    false
}

/// Parses a single cache-miss transcript using the lossless 64 KiB byte prefilter first.
pub(crate) fn parse_transcript_with_prefilter(
    path: &Path,
    mtime_ns: u128,
    byte_len: u64,
    db_workspaces: &BTreeMap<String, Vec<String>>,
) -> Option<CachedTranscriptPatterns> {
    if !file_contains_aice_signal(path) {
        let agy_uuid = extract_agy_uuid_from_path(path);
        let mut project_root = agy_uuid
            .as_ref()
            .and_then(|id| db_workspaces.get(id))
            .and_then(|ws| ws.first())
            .cloned()
            .unwrap_or_default();
        if let Some(parent) = resolve_swarm_worktree_from_db(&project_root, db_workspaces) {
            project_root = crate::analyze_transcript::normalize_path_str(&parent);
        }
        if !project_root.is_empty() {
            project_root = canonical_repo_root_standalone(&project_root);
        }
        let fallback_ts = (mtime_ns / 1_000_000) as u64;
        return Some(CachedTranscriptPatterns {
            mtime_ns,
            byte_len,
            min_ts_ms: fallback_ts,
            project_root,
            events: Vec::new(),
            anomaly_candidate: None,
            cleared_splices: Vec::new(),
        });
    }
    parse_transcript_patterns(path, mtime_ns, byte_len, db_workspaces)
}

pub(crate) fn load_transcript_index(index_path: &Path) -> BTreeMap<PathBuf, CachedTranscriptPatterns> {
    let mut out = BTreeMap::new();
    if !index_path.is_file() {
        return out;
    }
    let _ = stream_jsonl_lines(index_path, |line| {
        if let Some((path, entry)) = decode_index_line(line) {
            out.insert(path, entry);
        }
    });
    out
}

pub(crate) fn save_transcript_index(
    index_path: &Path,
    entries: &BTreeMap<PathBuf, CachedTranscriptPatterns>,
) -> std::io::Result<bool> {
    let mut payload = String::with_capacity(entries.len() * 256);
    for (path, entry) in entries {
        encode_index_line(path, entry, &mut payload);
        payload.push('\n');
    }
    write_atomic_locked(index_path, &payload)
}
