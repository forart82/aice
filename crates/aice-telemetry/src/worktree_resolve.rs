use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::env::normalize_lexical_path;

pub(crate) fn is_hard_ephemeral_path(path: &Path) -> bool {
    let raw_s = path.to_string_lossy();
    let norm: std::borrow::Cow<'_, str> = if raw_s.contains('\\') {
        std::borrow::Cow::Owned(raw_s.replace('\\', "/"))
    } else {
        raw_s
    };
    let trim = norm.trim_end_matches('/');
    if trim == "/tmp"
        || trim.starts_with("/tmp/")
        || trim == "/private/tmp"
        || trim.starts_with("/private/tmp/")
        || trim == "/var/tmp"
        || trim.starts_with("/var/tmp/")
        || trim == "/private/var/tmp"
        || trim.starts_with("/private/var/tmp/")
    {
        return true;
    }
    let sys_tmp = std::env::temp_dir().to_string_lossy().replace('\\', "/");
    let sys_tmp_trim = sys_tmp.trim_end_matches('/');
    if !sys_tmp_trim.is_empty()
        && sys_tmp_trim != "/tmp"
        && (trim == sys_tmp_trim || trim.starts_with(&format!("{sys_tmp_trim}/")))
    {
        return true;
    }
    if trim.contains("/scratch/teamwork") {
        return true;
    }
    let base = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let lower = trim.to_ascii_lowercase();
    base.starts_with("aice_bench_")
        || trim.contains("/aice_bench_")
        || base.starts_with("aice_golden_")
        || trim.contains("/aice_golden_")
        || lower.contains("stress-arena")
        || lower.contains("stress_arena")
        || has_holdout_bench_token(&lower)
}

pub(crate) fn is_worktree_or_swarm_marker(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/");
    let trim = norm.trim_end_matches('/');
    if trim.contains("/.worktrees/")
        || trim.ends_with("/.worktrees")
        || trim.contains("/.claude/worktrees/")
        || trim.ends_with("/.claude/worktrees")
        || trim.contains("/worktrees/")
        || trim.ends_with("/worktrees")
    {
        return true;
    }
    let base = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    base.starts_with("swarm-") || trim.contains("/swarm-")
}

fn has_holdout_bench_token(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    for i in 0..bytes.len().saturating_sub(3) {
        if bytes[i] == b'h'
            && bytes[i + 1] == b'o'
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
        {
            let prev_sep = i == 0 || matches!(bytes[i - 1], b'/' | b'_' | b'-');
            let next_sep = i + 4 == bytes.len() || matches!(bytes[i + 4], b'/' | b'_' | b'-');
            let num = (bytes[i + 2] - b'0') * 10 + (bytes[i + 3] - b'0');
            if prev_sep && next_sep && (1..=34).contains(&num) {
                return true;
            }
        }
    }
    false
}

/// Resolves a live git worktree path (whose `.git` file contains `gitdir: <repo>/.git/worktrees/<name>`)
/// back to its real non-ephemeral parent repository root.
pub fn resolve_worktree_parent_repo(path: &Path) -> Option<PathBuf> {
    if is_hard_ephemeral_path(path) {
        return None;
    }
    let mut cur = if path.is_file() {
        path.parent()?.to_path_buf()
    } else {
        path.to_path_buf()
    };
    for _ in 0..8 {
        let dot_git = cur.join(".git");
        if dot_git.is_file() {
            let mut raw = String::new();
            let mut file = File::open(&dot_git).ok()?;
            file.by_ref().take(1024).read_to_string(&mut raw).ok()?;
            let line = raw.lines().next()?.trim();
            let gitdir_raw = line.strip_prefix("gitdir:")?.trim();
            if gitdir_raw.is_empty() {
                return None;
            }
            let gitdir_path = if Path::new(gitdir_raw).is_absolute() {
                normalize_lexical_path(Path::new(gitdir_raw))
            } else {
                normalize_lexical_path(&cur.join(gitdir_raw))
            };
            let gnorm = gitdir_path.to_string_lossy().replace('\\', "/");
            if let Some((repo_part, _)) = gnorm.split_once("/.git/worktrees/") {
                let parent = PathBuf::from(repo_part);
                if !repo_part.is_empty()
                    && !is_hard_ephemeral_path(&parent)
                    && !is_worktree_or_swarm_marker(&parent)
                {
                    return Some(parent);
                }
            }
            return None;
        }
        if dot_git.is_dir() {
            return None;
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

/// Maps a live real-user worktree path to its parent repo root when resolvable; otherwise returns `path`.
pub fn resolve_effective_project_root(path: &Path) -> PathBuf {
    if is_worktree_or_swarm_marker(path)
        && let Some(parent) = resolve_worktree_parent_repo(path)
    {
        return parent;
    }
    path.to_path_buf()
}

/// Resolves a live or historical Antigravity swarm worktree path back to its real parent repo
/// using either the live `.git` file OR the `<parent-uuid>` entry in `conversation_summaries.db`.
pub(crate) fn resolve_swarm_worktree_from_db(
    raw_path: &str,
    db_workspaces: &BTreeMap<String, Vec<String>>,
) -> Option<String> {
    const MAX_HOPS: usize = 6;
    let marker = "/.gemini/antigravity-cli/worktrees/";
    let mut cur = raw_path.to_string();
    let mut visited = BTreeSet::new();
    for _ in 0..MAX_HOPS {
        let p = Path::new(&cur);
        if is_hard_ephemeral_path(p) {
            return None;
        }
        if let Some(parent) = resolve_worktree_parent_repo(p) {
            return Some(parent.to_string_lossy().replace('\\', "/"));
        }
        let norm = cur.replace('\\', "/");
        let idx = norm.find(marker)?;
        let rest = &norm[idx + marker.len()..];
        let parent_uuid = rest.split('/').next()?;
        if parent_uuid.len() != 36 || !visited.insert(parent_uuid.to_string()) {
            return None;
        }
        let uris = db_workspaces.get(parent_uuid)?;
        for u in uris {
            let up = Path::new(u);
            if !u.is_empty() && !is_hard_ephemeral_path(up) && !is_worktree_or_swarm_marker(up) {
                return Some(u.trim_end_matches('/').to_string());
            }
        }
        let next_wt = uris.iter().find(|u| {
            !u.is_empty()
                && !is_hard_ephemeral_path(Path::new(u))
                && u.replace('\\', "/").contains(marker)
        })?;
        cur = next_wt.clone();
    }
    None
}
