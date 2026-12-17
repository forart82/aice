use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use aice_governance::path_guard::resolve_contained_path;

pub(crate) fn build_allowed_pairs(
    project_root: &Path,
    allowed_roots: &[PathBuf],
) -> Vec<(PathBuf, Option<PathBuf>)> {
    allowed_roots
        .iter()
        .map(|r| {
            let raw = if r.is_relative() {
                lexical_normalize(&project_root.join(r))
            } else {
                lexical_normalize(r)
            };
            (raw, resolve_contained_path(r, project_root))
        })
        .collect()
}

pub(crate) fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn add_prefix_chains(
    rel: &Path,
    raw_base: Option<&Path>,
    canon_base: Option<&Path>,
    include_rel: bool,
    allowed_dirs: &mut BTreeSet<String>,
    allowed_paths: &mut BTreeSet<PathBuf>,
) {
    let mut prefix = PathBuf::new();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            let s = seg.to_string_lossy();
            if s.is_empty() || s == "." {
                continue;
            }
            allowed_dirs.insert(s.into_owned());
            prefix.push(seg);
            if include_rel {
                allowed_paths.insert(prefix.clone());
            }
            if let Some(rb) = raw_base {
                allowed_paths.insert(rb.join(&prefix));
            }
            if let Some(cb) = canon_base {
                allowed_paths.insert(cb.join(&prefix));
            }
        }
    }
}

pub(crate) fn record_rel_prefixes(
    path: &Path,
    root_norm: &Path,
    root_canon: &Path,
    allowed_pairs: &[(PathBuf, Option<PathBuf>)],
    allowed_dirs: &mut BTreeSet<String>,
    allowed_paths: &mut BTreeSet<PathBuf>,
) {
    let norm = lexical_normalize(path);
    if let Some(rel) = norm
        .strip_prefix(root_norm)
        .ok()
        .or_else(|| norm.strip_prefix(root_canon).ok())
    {
        add_prefix_chains(
            rel,
            Some(root_norm),
            Some(root_canon),
            true,
            allowed_dirs,
            allowed_paths,
        );
        return;
    }
    for (raw_root, canon_root) in allowed_pairs {
        if let Some(rel) = norm
            .strip_prefix(raw_root)
            .ok()
            .or_else(|| canon_root.as_deref().and_then(|cr| norm.strip_prefix(cr).ok()))
        {
            add_prefix_chains(
                rel,
                Some(raw_root.as_path()),
                canon_root.as_deref(),
                false,
                allowed_dirs,
                allowed_paths,
            );
            return;
        }
    }
}

pub(crate) fn has_git_component(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(s) if s == ".git"))
}

pub(crate) fn has_dot_components(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
}

pub(crate) fn is_special_file_name(name: &str, is_lockfile: bool) -> bool {
    name == "aice.config.json"
        || name.ends_with(".trivia.json")
        || name.starts_with('.')
        || is_lockfile
}

pub(crate) fn push_unique(out: &mut Vec<String>, val: &str) {
    if !out.iter().any(|existing| existing == val) {
        out.push(val.to_string());
    }
}

pub(crate) fn has_leading_dot_token(input: &str) -> bool {
    let bytes = input.as_bytes();
    bytes.iter().enumerate().any(|(i, &b)| {
        b == b'.'
            && (i == 0 || matches!(bytes[i - 1], b'/' | b'\\' | b',' | b'{'))
            && bytes
                .get(i + 1)
                .is_some_and(|&next| !matches!(next, b'/' | b'\\' | b'.' | b',' | b'}'))
    })
}

pub(crate) fn collect_special_file_names(
    paths: &BTreeSet<PathBuf>,
    is_lockfile: fn(&str) -> bool,
) -> Vec<String> {
    let mut names = Vec::new();
    for p in paths {
        if let Some(name) = p.file_name().and_then(|n| n.to_str())
            && is_special_file_name(name, is_lockfile(name))
        {
            push_unique(&mut names, name);
        }
    }
    names
}

pub(crate) fn add_target_with_prefixes(
    candidate: PathBuf,
    root_norm: &Path,
    root_canon: &Path,
    allowed_pairs: &[(PathBuf, Option<PathBuf>)],
    allowed_dirs: &mut BTreeSet<String>,
    allowed_paths: &mut BTreeSet<PathBuf>,
    target_paths: &mut BTreeSet<PathBuf>,
) {
    record_rel_prefixes(&candidate, root_norm, root_canon, allowed_pairs, allowed_dirs, allowed_paths);
    target_paths.insert(candidate);
}

pub(crate) fn collect_root_dirs(
    root_norm: &Path,
    root_canon: &Path,
    allowed_pairs: &[(PathBuf, Option<PathBuf>)],
) -> Vec<PathBuf> {
    let mut dirs = vec![root_norm.to_path_buf(), root_canon.to_path_buf()];
    for (raw, canon) in allowed_pairs {
        dirs.push(raw.clone());
        if let Some(c) = canon {
            dirs.push(c.clone());
        }
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

pub(crate) fn is_root_level_in_roots(dir_path: &Path, roots: &[PathBuf]) -> bool {
    let norm_buf;
    let p = if has_dot_components(dir_path) {
        norm_buf = lexical_normalize(dir_path);
        norm_buf.as_path()
    } else {
        dir_path
    };
    if roots
        .iter()
        .any(|r| p.strip_prefix(r).is_ok_and(|rel| rel.components().count() == 1))
    {
        return true;
    }
    p.is_relative() && p.components().count() == 1
}
