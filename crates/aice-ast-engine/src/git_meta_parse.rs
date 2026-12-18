//! Pure parsing, formatting, and read-only `.git` metadata helpers for `git_meta`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::git_meta::GitCommitSummary;

const SUBJECT_MAX_CHARS: usize = 52;

pub(crate) fn parse_blame_porcelain(out: &str, now_secs: u64) -> Option<GitCommitSummary> {
    let mut meta: HashMap<String, (String, u64, u64, String)> = HashMap::new();
    let mut cur_oid = String::new();
    let mut cur_line = 1usize;
    let mut best: Option<(bool, u64, u64, usize, String)> = None;

    for line in out.lines() {
        if line.starts_with('\t') {
            if !cur_oid.is_empty() {
                let dirty = cur_oid.bytes().all(|b| b == b'0');
                let (ats, cts) = meta.get(&cur_oid).map_or((0, 0), |m| (m.1, m.2));
                let cand = (dirty, ats, cts, cur_line, cur_oid.clone());
                if best.as_ref().is_none_or(|b| (cand.0, cand.1, cand.2) > (b.0, b.1, b.2)) {
                    best = Some(cand);
                }
            }
            continue;
        }
        let mut parts = line.split_whitespace();
        if let (Some(oid), Some(orig), Some(fin)) = (parts.next(), parts.next(), parts.next())
            && oid.len() == 40
            && oid.bytes().all(|b| b.is_ascii_hexdigit())
            && orig.bytes().all(|b| b.is_ascii_digit())
            && let Ok(ln) = fin.parse::<usize>()
        {
            cur_oid = oid.to_string();
            cur_line = ln;
            meta.entry(cur_oid.clone()).or_insert_with(|| (String::new(), 0, 0, String::new()));
            continue;
        }
        if let Some(entry) = meta.get_mut(&cur_oid) {
            if let Some(v) = line.strip_prefix("author ") {
                entry.0 = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("author-time ") {
                entry.1 = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("committer-time ") {
                entry.2 = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("summary ") {
                entry.3 = v.trim().to_string();
            }
        }
    }

    let (dirty, ts, _, ln, oid) = best?;
    let (author, _, _, summary) = meta.remove(&oid).unwrap_or_default();
    Some(if dirty {
        GitCommitSummary {
            hash: "dirty".to_string(),
            age: "uncommitted".to_string(),
            author: "local".to_string(),
            subject: "uncommitted changes".to_string(),
            line: Some(ln),
            dirty: true,
        }
    } else {
        GitCommitSummary {
            hash: oid.chars().take(7).collect(),
            age: format_age(now_secs, ts),
            author,
            subject: truncate_subject(&summary, SUBJECT_MAX_CHARS),
            line: Some(ln),
            dirty: false,
        }
    })
}

pub(crate) fn parse_log_lines(out: &str, now_secs: u64) -> Vec<(GitCommitSummary, u64)> {
    let mut rows = Vec::new();
    for line in out.lines() {
        let mut parts = line.splitn(4, '\x1f');
        let (Some(h), Some(ts_s), Some(author), Some(subj)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if h.trim().is_empty() {
            continue;
        }
        let ts = ts_s.trim().parse::<u64>().unwrap_or(0);
        rows.push((
            GitCommitSummary {
                hash: h.trim().chars().take(7).collect(),
                age: format_age(now_secs, ts),
                author: author.trim().to_string(),
                subject: truncate_subject(subj.trim(), SUBJECT_MAX_CHARS),
                line: None,
                dirty: false,
            },
            ts,
        ));
    }
    rows
}

fn resolve_git_dir(git_root: &Path) -> PathBuf {
    let dot_git = git_root.join(".git");
    if dot_git.is_file() {
        let txt = std::fs::read_to_string(&dot_git).unwrap_or_default();
        let raw = txt.trim().strip_prefix("gitdir:").map(str::trim).unwrap_or("");
        let p = PathBuf::from(raw);
        if p.is_absolute() { p } else { git_root.join(p) }
    } else {
        dot_git
    }
}

pub(crate) fn resolve_head_oid(git_root: &Path) -> String {
    let git_dir = resolve_git_dir(git_root);
    let head = std::fs::read_to_string(git_dir.join("HEAD")).unwrap_or_default();
    let head_t = head.trim();
    if let Some(ref_rel) = head_t.strip_prefix("ref:").map(str::trim) {
        let mut dirs = vec![git_dir.clone()];
        if let Ok(common_txt) = std::fs::read_to_string(git_dir.join("commondir")) {
            let common_raw = common_txt.trim();
            if !common_raw.is_empty() {
                let cp = PathBuf::from(common_raw);
                dirs.push(if cp.is_absolute() { cp } else { git_dir.join(cp) });
            }
        }
        for dir in &dirs {
            if let Ok(oid) = std::fs::read_to_string(dir.join(ref_rel)) {
                let t = oid.trim();
                if !t.is_empty() {
                    return t.to_string();
                }
            }
        }
        for dir in &dirs {
            if let Ok(packed) = std::fs::read_to_string(dir.join("packed-refs")) {
                for l in packed.lines() {
                    if let Some((oid, r)) = l.split_once(' ') && r.trim() == ref_rel {
                        return oid.trim().to_string();
                    }
                }
            }
        }
    }
    head_t.to_string()
}

pub(crate) fn file_wt_stamp(git_root: &Path, rel: &str) -> String {
    path_stamp(&git_root.join(rel))
}

pub(crate) fn git_index_stamp(git_root: &Path) -> String {
    path_stamp(&resolve_git_dir(git_root).join("index"))
}

fn path_stamp(path: &Path) -> String {
    let Ok(meta) = std::fs::metadata(path) else { return String::new(); };
    let ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!("{}:{ns}", meta.len())
}

pub(crate) fn normalize_git_rel(root: &Path, git_root: &Path, rel_path: &str) -> Option<String> {
    if rel_path.contains('\0') {
        return None;
    }
    let clean = rel_path.replace('\\', "/");
    if clean == ".." || clean.starts_with("../") || clean.contains("/../") {
        return None;
    }
    let p = Path::new(&clean);
    if p.is_absolute() {
        return p.strip_prefix(git_root).ok().map(|r| r.to_string_lossy().replace('\\', "/"));
    }
    if let Ok(sub) = root.strip_prefix(git_root) && !sub.as_os_str().is_empty() {
        return Some(sub.join(p).to_string_lossy().replace('\\', "/"));
    }
    Some(clean.trim_start_matches("./").to_string())
}

pub(crate) fn format_age(now_secs: u64, ts_secs: u64) -> String {
    let diff = now_secs.saturating_sub(ts_secs);
    if diff < 60 { "just now".to_string() }
    else if diff < 3600 { format!("{}m", diff / 60) }
    else if diff < 86_400 { format!("{}h", diff / 3600) }
    else if diff < 30 * 86_400 { format!("{}d", diff / 86_400) }
    else if diff < 365 * 86_400 { format!("{}mo", (diff / (30 * 86_400)).max(1)) }
    else { format!("{}y", (diff / (365 * 86_400)).max(1)) }
}

pub(crate) fn truncate_subject(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let cut: String = s.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{cut}...")
}

pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
