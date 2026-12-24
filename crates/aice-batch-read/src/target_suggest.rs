use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use aice_find_engine::rank_candidates;
use aice_governance::Governed;
use aice_governance::path_guard::{is_path_contained, resolve_contained_path};

use crate::gitignore::{GitIgnoreSet, to_rel_posix};

const MAX_SUGGESTIONS: usize = 5;
const MIN_SUGGEST_SCORE: f64 = 0.25;
const MIN_MULTI_FUZZY_SCORE: f64 = 0.55;
const MAX_SUBDIR_SCANS: usize = 16;
const MAX_DEPTH2_ENTRIES: usize = 128;

struct AncestorCand { name: String, rel: String, is_dir: bool, depth: usize }

/// Suggests closest matching entries for a missing explicit target path by checking
/// direct siblings (1-level) or walking to the nearest existing ancestor directory
/// strictly inside `project_root` / `allowed_read_roots` (rejecting symlinks & traversal).
pub(crate) fn suggest_missing_target_siblings(governed: &Governed, missing_raw: &str) -> Option<String> {
    let clean = missing_raw.replace('\\', "/");
    let want_dir = clean.ends_with('/') || !has_file_extension(&clean);
    let trimmed = clean.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." || trimmed.as_bytes().contains(&0) {
        return None;
    }

    let abs_target = resolve_in_cwd(governed.cwd(), trimmed);
    let norm_target = normalize_lexical(&abs_target)?;
    let root = governed.project_root();
    let allowed = &governed.config().allowed_read_roots;
    if !is_path_contained(&abs_target, root, allowed) || !is_path_contained(&norm_target, root, allowed) {
        return None;
    }

    let (base_root, ancestor, missing_segs) = find_nearest_existing_ancestor(&norm_target, root, allowed)?;
    if !ancestor.is_dir() || !is_path_contained(&ancestor, root, allowed) || is_symlink(&ancestor) {
        return None;
    }

    let show_hidden = missing_segs.iter().any(|s| s.starts_with('.'));
    let gi = GitIgnoreSet::from_root(root);
    let cands = collect_ancestor_candidates(
        &ancestor, &base_root, root, allowed, &gi, show_hidden, missing_segs.len() >= 2,
    );
    if cands.is_empty() {
        return None;
    }

    let mut scored = if missing_segs.len() == 1 {
        score_single_level(&missing_segs[0], &cands, want_dir)
    } else {
        score_multi_level(&missing_segs, &cands, want_dir)
    };
    if scored.is_empty() {
        return None;
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    let top: Vec<String> = scored.into_iter().take(MAX_SUGGESTIONS).map(|(_, _, rel)| rel).collect();
    Some(format!("Did you mean: {}", top.join(", ")))
}

fn find_nearest_existing_ancestor(
    norm_target: &Path,
    root: &Path,
    allowed: &[PathBuf],
) -> Option<(PathBuf, PathBuf, Vec<String>)> {
    let base_root = find_containing_base_root(norm_target, root, allowed)?;
    let rel_segs: Vec<String> = norm_target
        .strip_prefix(&base_root)
        .ok()?
        .components()
        .filter_map(|c| match c { Component::Normal(s) => s.to_str().map(str::to_string), _ => None })
        .collect();
    if rel_segs.is_empty() {
        return None;
    }

    let (mut cur, mut nearest_dir, mut matched) = (base_root.clone(), base_root.clone(), 0usize);
    for (idx, seg) in rel_segs.iter().enumerate() {
        cur.push(seg);
        let Ok(meta) = std::fs::symlink_metadata(&cur) else { break };
        if meta.file_type().is_symlink() {
            return None;
        }
        if meta.is_dir() {
            nearest_dir = cur.clone();
            matched = idx + 1;
        } else {
            break;
        }
    }
    let missing = rel_segs[matched..].to_vec();
    (!missing.is_empty()).then_some((base_root, nearest_dir, missing))
}

fn find_containing_base_root(norm_target: &Path, root: &Path, allowed: &[PathBuf]) -> Option<PathBuf> {
    let mut bases = Vec::with_capacity(allowed.len().saturating_mul(2) + 2);
    bases.extend(normalize_lexical(root));
    bases.extend(resolve_contained_path(root, root));
    for ar in allowed {
        bases.extend(normalize_lexical(ar));
        bases.extend(resolve_contained_path(ar, root));
    }
    bases.into_iter().filter(|b| norm_target.starts_with(b)).max_by_key(|b| b.as_os_str().len())
}

fn collect_ancestor_candidates(
    ancestor: &Path,
    base_root: &Path,
    root: &Path,
    allowed: &[PathBuf],
    gi: &GitIgnoreSet,
    show_hidden: bool,
    scan_depth2: bool,
) -> Vec<AncestorCand> {
    let Ok(rd) = std::fs::read_dir(ancestor) else { return Vec::new() };
    let (mut cands, mut subdirs) = (Vec::new(), Vec::new());
    for entry in rd.flatten() {
        let path = entry.path();
        let Some((name, is_dir)) = valid_entry(&path, root, allowed, gi, show_hidden) else { continue };
        if is_dir {
            subdirs.push((name.clone(), path.clone()));
        }
        cands.push(AncestorCand { name, rel: to_rel_posix(root, &path), is_dir, depth: 1 });
    }
    if scan_depth2 && ancestor != base_root {
        subdirs.sort_by(|a, b| a.0.cmp(&b.0));
        let mut added = 0usize;
        for (_, sub_path) in subdirs.into_iter().take(MAX_SUBDIR_SCANS) {
            let Ok(sub_rd) = std::fs::read_dir(&sub_path) else { continue };
            for entry in sub_rd.flatten() {
                if added >= MAX_DEPTH2_ENTRIES {
                    return cands;
                }
                let path = entry.path();
                let Some((name, is_dir)) = valid_entry(&path, root, allowed, gi, show_hidden) else { continue };
                cands.push(AncestorCand { name, rel: to_rel_posix(root, &path), is_dir, depth: 2 });
                added += 1;
            }
        }
    }
    cands
}

fn valid_entry(path: &Path, root: &Path, allowed: &[PathBuf], gi: &GitIgnoreSet, show_hidden: bool) -> Option<(String, bool)> {
    let name = path.file_name().and_then(|n| n.to_str())?;
    if name.is_empty() || (!show_hidden && name.starts_with('.')) || matches!(name, ".git" | "target" | "node_modules") {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !is_path_contained(path, root, allowed) {
        return None;
    }
    let is_dir = meta.is_dir();
    (!gi.is_ignored(path, is_dir)).then(|| (name.to_string(), is_dir))
}

fn push_if_above_min(scored: &mut Vec<(f64, bool, String)>, score: f64, cand: &AncestorCand, want_dir: bool) {
    if score >= MIN_SUGGEST_SCORE {
        let type_bonus = if want_dir == cand.is_dir { 0.04 } else { 0.0 };
        scored.push((score + type_bonus, cand.is_dir, cand.rel.clone()));
    }
}

fn score_single_level(missing_name: &str, cands: &[AncestorCand], want_dir: bool) -> Vec<(f64, bool, String)> {
    let missing_stem = strip_extension(missing_name);
    let q_low = missing_stem.to_ascii_lowercase();
    let q_tokens = split_name_tokens(&q_low);
    let names: Vec<String> = cands.iter().map(|c| strip_extension(&c.name).to_string()).collect();
    let base_scores: HashMap<String, f64> = rank_candidates(missing_stem, &names)
        .into_iter()
        .map(|m| (m.target.to_ascii_lowercase(), m.score))
        .collect();

    let mut scored = Vec::new();
    for cand in cands {
        let stem_low = strip_extension(&cand.name).to_ascii_lowercase();
        let mut score = base_scores.get(&stem_low).copied().unwrap_or(0.0);
        if stem_low.starts_with(&q_low) || q_low.starts_with(&stem_low) {
            score = score.max(0.92);
        } else if stem_low.contains(&q_low) || q_low.contains(&stem_low) {
            score = score.max(0.80);
        } else {
            let n_tokens = split_name_tokens(&stem_low);
            let shared = q_tokens.iter().filter(|t| t.len() >= 2 && n_tokens.contains(*t)).count();
            if shared > 0 {
                score = score.max(0.35 + 0.55 * (shared as f64 / q_tokens.len().max(n_tokens.len()).max(1) as f64));
            }
        }
        push_if_above_min(&mut scored, score, cand, want_dir);
    }
    scored
}

fn score_multi_level(missing_segs: &[String], cands: &[AncestorCand], want_dir: bool) -> Vec<(f64, bool, String)> {
    let names: Vec<String> = cands.iter().map(|c| strip_extension(&c.name).to_string()).collect();
    let seg_rank_maps: Vec<HashMap<String, f64>> = missing_segs
        .iter()
        .map(|seg| {
            let stem = strip_extension(seg);
            if stem.len() < 4 { return HashMap::new(); }
            rank_candidates(stem, &names)
                .into_iter()
                .filter(|m| m.score >= MIN_MULTI_FUZZY_SCORE)
                .map(|m| (m.target.to_ascii_lowercase(), m.score))
                .collect()
        })
        .collect();

    let mut scored = Vec::new();
    for cand in cands {
        let stem_low = strip_extension(&cand.name).to_ascii_lowercase();
        let n_tokens = split_name_tokens(&stem_low);
        let depth_w = if cand.depth == 1 { 1.0 } else { 0.92 };
        let mut best = 0.0f64;
        for (seg_idx, seg_raw) in missing_segs.iter().enumerate() {
            let seg_low = strip_extension(seg_raw).to_ascii_lowercase();
            let seg_tokens = split_name_tokens(&seg_low);
            let mut s = 0.0f64;
            if stem_low == seg_low {
                s = 0.95;
            } else if seg_low.len() >= 4 && stem_low.len() >= 4 {
                if stem_low.starts_with(&seg_low) || seg_low.starts_with(&stem_low) { s = s.max(0.90); }
                else if stem_low.contains(&seg_low) || seg_low.contains(&stem_low) { s = s.max(0.80); }
                if let Some(&b) = seg_rank_maps[seg_idx].get(&stem_low) { s = s.max(b); }
            }
            let shared = seg_tokens.iter().filter(|t| t.len() >= 2 && n_tokens.contains(*t)).count();
            if shared >= 2 || seg_tokens.iter().any(|t| t.len() >= 3 && n_tokens.contains(*t)) {
                s = s.max(0.35 + 0.55 * (shared as f64 / seg_tokens.len().max(n_tokens.len()).max(1) as f64));
            }
            best = best.max(s * depth_w * if seg_idx == 0 { 1.0 } else { 0.96 });
        }
        push_if_above_min(&mut scored, best, cand, want_dir);
    }
    scored
}

fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn normalize_lexical(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Component::RootDir),
            Component::CurDir => {}
            Component::ParentDir => if !out.pop() { return None; },
            Component::Normal(s) => out.push(s),
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn split_name_tokens(s: &str) -> HashSet<&str> {
    s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect()
}

fn strip_extension(name: &str) -> &str {
    match name.rfind('.') { Some(dot) if dot > 0 && dot + 1 < name.len() => &name[..dot], _ => name }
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
