use std::collections::BTreeMap;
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

pub(crate) fn roots_refer_to_same_project(a: &str, b: &str) -> bool {
    let na = normalize_root(a);
    let nb = normalize_root(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    if (na.contains('/') || na.contains('\\')) && (nb.contains('/') || nb.contains('\\')) {
        return canonical_root_str(&na) == canonical_root_str(&nb);
    }
    false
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

pub(crate) fn find_covered_root_key<'a, T>(
    proj_events: &'a std::collections::BTreeMap<String, Vec<T>>,
    cand_root: &str,
    cand_name: &str,
    get_name: impl Fn(&T) -> &str,
) -> Option<&'a str> {
    if proj_events.contains_key(cand_root) {
        return proj_events.get_key_value(cand_root).map(|(k, _)| k.as_str());
    }
    let norm_cand = normalize_root(cand_root);
    let is_bare = !cand_root.contains('/') && !cand_root.contains('\\') && cand_root != "<unknown>";
    proj_events
        .iter()
        .find(|(existing_root, pevs)| {
            (!norm_cand.is_empty() && normalize_root(existing_root) == norm_cand)
                || roots_refer_to_same_project(existing_root, cand_root)
                || (is_bare
                    && pevs.first().is_some_and(|e| {
                        let pn = get_name(e);
                        pn.eq_ignore_ascii_case(cand_root) || pn.eq_ignore_ascii_case(cand_name)
                    }))
        })
        .map(|(k, _)| k.as_str())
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
