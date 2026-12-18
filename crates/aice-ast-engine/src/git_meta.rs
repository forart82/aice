//! Audited read-only Git metadata module (sole `git` subprocess boundary).
//! Invokes strictly literal `"git"` with `"--no-pager"`, bounded timeouts, and zero shell usage.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::git_meta_parse::{
    file_wt_stamp, git_index_stamp, normalize_git_rel, now_unix_secs, parse_blame_porcelain,
    parse_log_lines, resolve_head_oid,
};

pub const PER_CALL_TIMEOUT_MS: u64 = 150;
pub const PER_REQUEST_TIMEOUT_MS: u64 = 350;
pub const HIGH_CHURN_THRESHOLD: usize = 3;
const MAX_CACHE_ENTRIES: usize = 2048;
const MAX_GIT_OUT_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitSummary {
    pub hash: String,
    pub age: String,
    pub author: String,
    pub subject: String,
    pub line: Option<usize>,
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitMetaReport {
    pub latest: GitCommitSummary,
    pub file_churn_30d: usize,
    pub history: Vec<GitCommitSummary>,
}

#[derive(Debug, Clone, Copy)]
pub struct GitBudget {
    deadline: Instant,
    per_call: Duration,
}

impl Default for GitBudget {
    fn default() -> Self {
        Self::new(
            Duration::from_millis(PER_CALL_TIMEOUT_MS),
            Duration::from_millis(PER_REQUEST_TIMEOUT_MS),
        )
    }
}

impl GitBudget {
    pub fn new(per_call: Duration, per_request: Duration) -> Self {
        Self { deadline: Instant::now() + per_request, per_call }
    }

    pub fn remaining(&self) -> Option<Duration> {
        let now = Instant::now();
        (self.deadline > now).then(|| self.deadline.saturating_duration_since(now))
    }

    fn call_timeout(&self) -> Option<Duration> {
        let rem = self.remaining()?;
        let t = rem.min(self.per_call);
        (!t.is_zero()).then_some(t)
    }
}

type CacheKey = (PathBuf, String, String, (usize, usize), usize);

#[derive(Clone)]
enum CacheVal {
    Blame(Option<GitCommitSummary>),
    Churn(Option<GitMetaReport>),
    History(Vec<GitCommitSummary>),
    Dirty(bool),
}

thread_local! {
    static GIT_CACHE: RefCell<HashMap<CacheKey, CacheVal>> = RefCell::new(HashMap::new());
}

pub fn clear_git_meta_cache() {
    GIT_CACHE.with(|c| c.borrow_mut().clear());
}

pub fn has_git_root(project_root: &Path) -> Option<PathBuf> {
    let mut cur = if project_root.is_file() { project_root.parent()? } else { project_root };
    loop {
        if cur.join(".git").exists() {
            return Some(cur.to_path_buf());
        }
        cur = cur.parent()?;
    }
}

pub fn blame_line_span(
    root: &Path,
    rel_path: &str,
    start_line: usize,
    end_line: usize,
    budget: &GitBudget,
) -> Option<GitCommitSummary> {
    let git_root = has_git_root(root)?;
    let rel = normalize_git_rel(root, &git_root, rel_path)?;
    let (s, e) = (start_line.max(1), end_line.max(start_line.max(1)));
    let head_key = format!("{}|{}", resolve_head_oid(&git_root), file_wt_stamp(&git_root, &rel));
    let key = (git_root.clone(), head_key, rel.clone(), (s, e), 0usize);
    if let Some(CacheVal::Blame(v)) = cache_get(&key) {
        return v;
    }
    let span_arg = format!("{s},{e}");
    let out = run_git_readonly(&git_root, &["blame", "--porcelain", "-L", &span_arg, "--", &rel], budget);
    let res = out.as_deref().and_then(|txt| parse_blame_porcelain(txt, now_unix_secs()));
    if out.is_some() {
        cache_put(key, CacheVal::Blame(res.clone()));
    }
    res
}

pub fn file_churn_and_latest(root: &Path, rel_path: &str, budget: &GitBudget) -> Option<GitMetaReport> {
    let git_root = has_git_root(root)?;
    let rel = normalize_git_rel(root, &git_root, rel_path)?;
    let key = (git_root.clone(), resolve_head_oid(&git_root), rel.clone(), (0, 0), 5usize);
    if let Some(CacheVal::Churn(v)) = cache_get(&key) {
        return v;
    }
    let out = run_git_readonly(
        &git_root,
        &["log", "-n", "5", "--format=%h%x1f%ct%x1f%an%x1f%s", "--", &rel],
        budget,
    );
    let now = now_unix_secs();
    let res = out.as_deref().and_then(|txt| {
        let rows = parse_log_lines(txt, now);
        let latest = rows.first()?.0.clone();
        let file_churn_30d = rows.iter().filter(|(_, ct)| now.saturating_sub(*ct) <= 30 * 86_400).count();
        Some(GitMetaReport { latest, file_churn_30d, history: Vec::new() })
    });
    if out.is_some() {
        cache_put(key, CacheVal::Churn(res.clone()));
    }
    res
}

pub fn symbol_line_history(
    root: &Path,
    rel_path: &str,
    start_line: usize,
    end_line: usize,
    limit: usize,
    budget: &GitBudget,
) -> Vec<GitCommitSummary> {
    let Some(git_root) = has_git_root(root) else { return Vec::new(); };
    let Some(rel) = normalize_git_rel(root, &git_root, rel_path) else { return Vec::new(); };
    let (s, e, lim) = (start_line.max(1), end_line.max(start_line.max(1)), limit.clamp(1, 10));
    let key = (git_root.clone(), resolve_head_oid(&git_root), rel.clone(), (s, e), lim);
    if let Some(CacheVal::History(v)) = cache_get(&key) {
        return v;
    }
    let (lim_s, l_arg) = (lim.to_string(), format!("{s},{e}:{rel}"));
    let out = run_git_readonly(
        &git_root,
        &["log", "-n", &lim_s, "--no-patch", "-L", &l_arg, "--format=%h%x1f%ct%x1f%an%x1f%s"],
        budget,
    );
    let now = now_unix_secs();
    let res = out
        .as_deref()
        .map(|txt| parse_log_lines(txt, now).into_iter().map(|(c, _)| c).collect::<Vec<_>>())
        .unwrap_or_default();
    if out.is_some() {
        cache_put(key, CacheVal::History(res.clone()));
    }
    res
}

pub fn is_file_dirty(root: &Path, rel_path: &str, budget: &GitBudget) -> bool {
    let Some(git_root) = has_git_root(root) else { return false; };
    let Some(rel) = normalize_git_rel(root, &git_root, rel_path) else { return false; };
    let head_key = format!("{}|{}|{}", resolve_head_oid(&git_root), file_wt_stamp(&git_root, &rel), git_index_stamp(&git_root));
    let key = (git_root.clone(), head_key, rel.clone(), (0, 0), 1usize);
    if let Some(CacheVal::Dirty(v)) = cache_get(&key) {
        return v;
    }
    let lit = format!(":(literal){rel}");
    let out = run_git_readonly(&git_root, &["status", "--porcelain", "--", &lit], budget);
    let dirty = out.as_deref().is_some_and(|txt| !txt.trim().is_empty());
    if out.is_some() {
        cache_put(key, CacheVal::Dirty(dirty));
    }
    dirty
}

pub fn focused_symbol_git_meta(
    root: &Path,
    rel_path: &str,
    start_line: usize,
    end_line: usize,
    budget: &GitBudget,
) -> Option<GitMetaReport> {
    let mut report = file_churn_and_latest(root, rel_path, budget)?;
    if let Some(blame) = blame_line_span(root, rel_path, start_line, end_line, budget) {
        report.latest = blame;
    }
    if report.file_churn_30d >= HIGH_CHURN_THRESHOLD {
        report.history = symbol_line_history(root, rel_path, start_line, end_line, 5, budget);
    }
    Some(report)
}

fn run_git_readonly(git_root: &Path, args: &[&str], budget: &GitBudget) -> Option<String> {
    let timeout = budget.call_timeout()?;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(git_root)
        .arg("--no-pager")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let reader = child.stdout.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            while buf.len() < MAX_GIT_OUT_BYTES {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n.min(MAX_GIT_OUT_BYTES - buf.len())]),
                }
            }
            buf
        })
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(3)),
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let bytes = reader.and_then(|h| h.join().ok()).unwrap_or_default();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn cache_get(key: &CacheKey) -> Option<CacheVal> {
    GIT_CACHE.with(|c| c.borrow().get(key).cloned())
}

fn cache_put(key: CacheKey, val: CacheVal) {
    GIT_CACHE.with(|c| {
        let mut map = c.borrow_mut();
        if map.len() >= MAX_CACHE_ENTRIES {
            map.clear();
        }
        map.insert(key, val);
    });
}
