use std::collections::HashSet;
use std::path::{Path, PathBuf};

use aice_find_engine::rank_candidates;
use aice_governance::Governed;
use aice_governance::path_guard::is_path_contained;

use crate::gitignore::{GitIgnoreSet, to_rel_posix};

const MAX_SUGGESTIONS: usize = 5;
const MIN_SUGGEST_SCORE: f64 = 0.25;

/// Suggests closest matching sibling directories/files in the parent directory of a missing
/// explicit target path (e.g. `crates/apb-l10n` -> `Did you mean: crates/apb-l10n-media`).
/// Strictly contained within `project_root` / `allowed_read_roots` and filtered for relevance.
pub(crate) fn suggest_missing_target_siblings(
    governed: &Governed,
    missing_raw: &str,
) -> Option<String> {
    let clean = missing_raw.replace('\\', "/");
    let want_dir = clean.ends_with('/') || !has_file_extension(&clean);
    let trimmed = clean.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return None;
    }

    let abs_target = resolve_in_cwd(governed.cwd(), trimmed);
    let parent = abs_target.parent()?;
    let missing_name = abs_target.file_name()?.to_str()?;
    if missing_name.is_empty() {
        return None;
    }

    let root = governed.project_root();
    let allowed = &governed.config().allowed_read_roots;
    if !parent.is_dir() || !is_path_contained(parent, root, allowed) {
        return None;
    }
    if std::fs::read_link(parent).is_ok() {
        return None;
    }

    let show_hidden = missing_name.starts_with('.');
    let gi = GitIgnoreSet::from_root(root);
    let Ok(rd) = std::fs::read_dir(parent) else {
        return None;
    };

    let mut siblings: Vec<(String, String, bool)> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.is_empty() || (!show_hidden && name.starts_with('.')) {
            continue;
        }
        if matches!(name, ".git" | "target" | "node_modules") {
            continue;
        }
        if std::fs::read_link(&path).is_ok() || !is_path_contained(&path, root, allowed) {
            continue;
        }
        let is_dir = path.is_dir();
        if gi.is_ignored(&path, is_dir) {
            continue;
        }
        let rel = to_rel_posix(root, &path);
        siblings.push((name.to_string(), rel, is_dir));
    }
    if siblings.is_empty() {
        return None;
    }

    let missing_stem = strip_extension(missing_name);
    let q_low = missing_stem.to_ascii_lowercase();
    let q_tokens = split_name_tokens(&q_low);

    let names: Vec<String> = siblings.iter().map(|(n, _, _)| strip_extension(n).to_string()).collect();
    let base_scores: std::collections::HashMap<String, f64> = rank_candidates(missing_stem, &names)
        .into_iter()
        .map(|m| (m.target.to_ascii_lowercase(), m.score))
        .collect();

    let mut scored: Vec<(f64, bool, String)> = Vec::new();
    for (name, rel, is_dir) in siblings {
        let stem_low = strip_extension(&name).to_ascii_lowercase();
        let mut score = base_scores.get(&stem_low).copied().unwrap_or(0.0);
        if stem_low.starts_with(&q_low) || q_low.starts_with(&stem_low) {
            score = score.max(0.92);
        } else if stem_low.contains(&q_low) || q_low.contains(&stem_low) {
            score = score.max(0.80);
        } else {
            let n_tokens = split_name_tokens(&stem_low);
            let shared = q_tokens.iter().filter(|t| t.len() >= 2 && n_tokens.contains(*t)).count();
            if shared > 0 {
                let denom = q_tokens.len().max(n_tokens.len()).max(1) as f64;
                let tok_score = 0.35 + 0.55 * (shared as f64 / denom);
                score = score.max(tok_score);
            }
        }
        if score >= MIN_SUGGEST_SCORE {
            let type_bonus = if want_dir == is_dir { 0.04 } else { 0.0 };
            scored.push((score + type_bonus, is_dir, rel));
        }
    }

    if scored.is_empty() {
        return None;
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    let top: Vec<String> = scored
        .into_iter()
        .take(MAX_SUGGESTIONS)
        .map(|(_, _, rel)| rel)
        .collect();
    Some(format!("Did you mean: {}", top.join(", ")))
}

fn split_name_tokens(s: &str) -> HashSet<&str> {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect()
}

fn strip_extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => &name[..dot],
        _ => name,
    }
}

pub(crate) fn looks_like_dir_target(path: &str) -> bool {
    let clean = path.replace('\\', "/");
    clean.ends_with('/') || !has_file_extension(&clean)
}

fn has_file_extension(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    base.rfind('.').is_some_and(|dot| dot > 0 && dot + 1 < base.len())
}

fn resolve_in_cwd(cwd: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) }
}
