use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use aice_governance::find_project_root;

use crate::env::{
    canonicalize_or_normalize, is_explicit_project_path_query, resolve_project_filter_target,
};

pub(crate) fn normalize_root(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let trimmed = replaced.trim_end_matches('/');
    if trimmed.is_empty() && replaced.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn normalize_root_cow(raw: &str) -> Cow<'_, str> {
    let trimmed = raw.trim();
    if !trimmed.contains('\\') {
        let stripped = trimmed.trim_end_matches('/');
        if stripped.is_empty() && trimmed.starts_with('/') {
            return Cow::Borrowed("/");
        }
        return Cow::Borrowed(stripped);
    }
    Cow::Owned(normalize_root(raw))
}

pub(crate) fn canonical_root_str(raw: &str) -> String {
    let norm = normalize_root(raw);
    if norm.is_empty() || norm == "<unknown>" {
        return norm;
    }
    if !norm.contains('/') {
        return norm;
    }
    normalize_root(&canonicalize_or_normalize(Path::new(&norm)).to_string_lossy())
}

pub(crate) fn canonical_root_matches<'a>(raw: &'a str, target: &str, memo: &mut HashMap<&'a str, String>) -> bool {
    if let Some(hit) = memo.get(raw) {
        return hit == target;
    }
    let canon = canonical_root_str(raw);
    let eq = canon == target;
    memo.insert(raw, canon);
    eq
}

#[derive(Debug, Clone)]
pub(crate) struct ExplicitPathMatcher {
    is_dot: bool,
    dot_cwd_root: String,
    dot_target_root: String,
    cand_raw: String,
    cand_lex: String,
    cand_proj_root: String,
    cand_norm: String,
    cand_root: String,
}

impl ExplicitPathMatcher {
    pub(crate) fn new(filter: &str, cwd: &Path) -> Self {
        let trimmed = filter.trim();
        if trimmed == "." {
            let cwd_root = normalize_root(&find_project_root(cwd).to_string_lossy());
            let target_root = normalize_root(&resolve_project_filter_target(Some("."), cwd).to_string_lossy());
            return Self {
                is_dot: true,
                dot_cwd_root: cwd_root,
                dot_target_root: target_root,
                cand_raw: String::new(),
                cand_lex: String::new(),
                cand_proj_root: String::new(),
                cand_norm: String::new(),
                cand_root: String::new(),
            };
        }
        let cand = if Path::new(trimmed).is_absolute() {
            PathBuf::from(trimmed)
        } else {
            cwd.join(trimmed)
        };
        let cand_raw = normalize_root(&cand.to_string_lossy());
        let cand_norm = normalize_root(&canonicalize_or_normalize(&cand).to_string_lossy());
        let cand_root = normalize_root(&resolve_project_filter_target(Some(trimmed), cwd).to_string_lossy());
        let cand_proj_root = normalize_root(&find_project_root(&cand).to_string_lossy());
        Self {
            is_dot: false,
            dot_cwd_root: String::new(),
            dot_target_root: String::new(),
            cand_raw: cand_raw.clone(),
            cand_lex: cand_raw,
            cand_proj_root,
            cand_norm,
            cand_root,
        }
    }

    pub(crate) fn matches<'a>(&self, project_root: &'a str, memo: &mut HashMap<&'a str, String>) -> bool {
        let ev_norm = normalize_root_cow(project_root);
        let ev_ref = ev_norm.as_ref();
        if self.is_dot {
            if ev_ref == self.dot_cwd_root || ev_ref == self.dot_target_root {
                return true;
            }
            return !ev_ref.is_empty() && canonical_root_matches(project_root, &self.dot_target_root, memo);
        }
        if ev_ref == self.cand_lex
            || ev_ref == self.cand_raw
            || ev_ref == self.cand_proj_root
            || ev_ref == self.cand_norm
            || ev_ref == self.cand_root
        {
            return true;
        }
        if ev_ref.is_empty() {
            return false;
        }
        canonical_root_matches(project_root, &self.cand_norm, memo)
            || canonical_root_matches(project_root, &self.cand_root, memo)
    }

    pub(crate) fn matches_cached(&self, project_root: &str, hit_memo: &mut HashMap<String, bool>) -> bool {
        if let Some(&hit) = hit_memo.get(project_root) {
            return hit;
        }
        let mut local: HashMap<&str, String> = HashMap::new();
        let hit = self.matches(project_root, &mut local);
        hit_memo.insert(project_root.to_string(), hit);
        hit
    }
}

/// Request-scoped memoized project matcher eliminating repeated `canonicalize` / `find_project_root`
/// syscalls across tens of thousands of telemetry rows.
pub(crate) struct ProjectFilterMatcher<'a> {
    trimmed: &'a str,
    explicit: Option<ExplicitPathMatcher>,
    disambig: Option<String>,
    hit_memo: HashMap<String, bool>,
}

impl<'a> ProjectFilterMatcher<'a> {
    pub(crate) fn new(filter: &'a str, cwd: &Path, disambig: Option<String>) -> Self {
        let trimmed = filter.trim();
        let explicit = (!trimmed.is_empty() && is_explicit_project_path_query(trimmed))
            .then(|| ExplicitPathMatcher::new(trimmed, cwd));
        Self { trimmed, explicit, disambig, hit_memo: HashMap::new() }
    }

    pub(crate) fn matches(&mut self, project_root: &str, project_name: &str) -> bool {
        if self.trimmed.is_empty() {
            return true;
        }
        if let Some(ref em) = self.explicit {
            return em.matches_cached(project_root, &mut self.hit_memo);
        }
        if let Some(ref target_canon) = self.disambig {
            if let Some(&hit) = self.hit_memo.get(project_root) {
                return hit;
            }
            let ev_canon = canonical_root_str(project_root);
            let hit = !ev_canon.is_empty() && ev_canon == *target_canon;
            self.hit_memo.insert(project_root.to_string(), hit);
            return hit;
        }
        matches_bare_name(project_root, project_name, self.trimmed)
    }
}

pub(crate) fn matches_explicit_path_filter(
    project_root: &str,
    filter: &str,
    cwd: &Path,
) -> bool {
    let trimmed = filter.trim();
    if trimmed.is_empty() {
        return true;
    }
    let ev_raw = Path::new(project_root);
    let ev_norm = normalize_root(project_root);
    let ev_canon = (!ev_norm.is_empty()).then(|| canonicalize_or_normalize(Path::new(&ev_norm)));
    if trimmed == "." {
        let target_root = resolve_project_filter_target(Some("."), cwd);
        return ev_raw == find_project_root(cwd)
            || ev_raw == target_root
            || ev_canon.as_deref() == Some(target_root.as_path());
    }
    let cand = if Path::new(trimmed).is_absolute() {
        PathBuf::from(trimmed)
    } else {
        cwd.join(trimmed)
    };
    let cand_norm = canonicalize_or_normalize(&cand);
    let cand_root = resolve_project_filter_target(Some(trimmed), cwd);
    let cand_lex = normalize_root(&cand.to_string_lossy());
    ev_norm == cand_lex
        || ev_raw == cand
        || ev_raw == find_project_root(&cand)
        || ev_raw == cand_norm
        || ev_raw == cand_root
        || ev_canon.as_deref() == Some(cand_norm.as_path())
        || ev_canon.as_deref() == Some(cand_root.as_path())
}

pub(crate) fn matches_bare_name(project_root: &str, project_name: &str, filter: &str) -> bool {
    let base = Path::new(project_root)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    project_name.eq_ignore_ascii_case(filter) || base.eq_ignore_ascii_case(filter)
}

pub(crate) fn disambiguate_bare_project_filter<'a, I>(
    filter: &str,
    cwd: &Path,
    candidates: I,
) -> Option<String>
where
    I: IntoIterator<Item = (&'a str, &'a str, u64)>,
{
    let trimmed = filter.trim();
    if trimmed.is_empty() || is_explicit_project_path_query(trimmed) {
        return None;
    }
    let mut by_canon: BTreeMap<String, u64> = BTreeMap::new();
    for (root, name, ts) in candidates {
        if root.is_empty() || root == "<unknown>" {
            continue;
        }
        if !matches_bare_name(root, name, trimmed) {
            continue;
        }
        let canon = canonical_root_str(root);
        let entry = by_canon.entry(canon).or_insert(0);
        if ts > *entry {
            *entry = ts;
        }
    }
    if by_canon.len() <= 1 {
        return by_canon.into_keys().next();
    }
    let cwd_root = canonical_root_str(&find_project_root(cwd).to_string_lossy());
    if by_canon.contains_key(&cwd_root) {
        return Some(cwd_root);
    }
    by_canon
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
        .map(|(k, _)| k)
}

pub(crate) fn matches_project_with_disambiguated(
    project_root: &str,
    project_name: &str,
    filter: &str,
    cwd: &Path,
    disambiguated_canon: Option<&str>,
) -> bool {
    let trimmed = filter.trim();
    if trimmed.is_empty() {
        return true;
    }
    if is_explicit_project_path_query(trimmed) {
        return matches_explicit_path_filter(project_root, trimmed, cwd);
    }
    if let Some(target_canon) = disambiguated_canon {
        let ev_canon = canonical_root_str(project_root);
        return !ev_canon.is_empty() && ev_canon == target_canon;
    }
    matches_bare_name(project_root, project_name, trimmed)
}
