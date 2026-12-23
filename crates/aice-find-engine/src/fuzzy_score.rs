use crate::fuzzy_rank::{FuzzyMatch, FuzzyResolveOpts};
use crate::trigram::{
    edit_distance_with_substring_bonus, levenshtein_similarity, padded_trigram_similarity,
    subsequence_boundary_score, trigram_similarity,
};

pub(crate) fn score_pair(q: &str, cand: &str) -> f64 {
    if q.is_empty() || cand.is_empty() {
        return 0.0;
    }
    if cand == q {
        return 0.97;
    }
    let q_low = q.to_lowercase();
    let c_low = cand.to_lowercase();
    if c_low == q_low {
        return 0.96;
    }
    let q_len = q_low.chars().count().max(1) as f64;
    let c_len = c_low.chars().count().max(1) as f64;

    if c_low.starts_with(&q_low) {
        return (0.85 + 0.10 * (q_len / c_len)).min(0.95);
    }
    if c_low.contains(&q_low) {
        return (0.72 + 0.13 * (q_len / c_len)).min(0.85);
    }

    let tri = trigram_similarity(&q_low, &c_low);
    let ptri = padded_trigram_similarity(&q_low, &c_low);
    let lev = levenshtein_similarity(&q_low, &c_low);
    let sub = subsequence_boundary_score(q, cand);
    let dist = edit_distance_with_substring_bonus(&q_low, &c_low);
    let max_dist = (q_low.chars().count() / 2).max(3);

    if tri == 0.0 && sub == 0.0 && dist > max_dist {
        return 0.0;
    }

    let typo_score = 0.45 * ptri + 0.55 * lev;
    let blended = 0.35 * ptri + 0.40 * lev + 0.25 * sub;
    let acronym_boost = if sub >= 0.70 { 0.55 * sub } else { 0.0 };
    let raw = typo_score.max(blended).max(acronym_boost);
    if raw < 0.25 && sub < 0.5 && tri == 0.0 {
        0.0
    } else {
        raw.clamp(0.0, 0.94)
    }
}

pub(crate) fn normalize_sep(s: &str) -> String {
    s.replace('\\', "/").replace("::", "/")
}

pub(crate) fn extract_basename_and_stem(norm: &str) -> (&str, &str) {
    let base = norm.rsplit('/').next().unwrap_or(norm);
    let stem = base.rsplit_once('.').map_or(base, |(s, _)| {
        if s.is_empty() { base } else { s }
    });
    (base, stem)
}

fn ext_of<'a>(base: &'a str, stem: &str) -> Option<&'a str> {
    base.strip_prefix(stem).and_then(|s| s.strip_prefix('.'))
}

pub(crate) fn score_qualified_basename(q_norm: &str, c_norm: &str) -> f64 {
    let (q_base, q_stem) = extract_basename_and_stem(q_norm);
    let (c_base, c_stem) = extract_basename_and_stem(c_norm);
    if q_base.is_empty() || c_base.is_empty() {
        return 0.0;
    }
    if c_base == q_base {
        return 1.0;
    }
    if c_base.to_lowercase() == q_base.to_lowercase() {
        return 0.98;
    }
    match (ext_of(q_base, q_stem), ext_of(c_base, c_stem)) {
        (Some(qe), Some(ce)) if qe.eq_ignore_ascii_case(ce) => score_pair(q_stem, c_stem),
        (None, Some(_)) => score_pair(q_base, c_base).max(score_pair(q_base, c_stem) * 0.95),
        _ => score_pair(q_base, c_base),
    }
}

fn dir_segments(norm: &str) -> Vec<&str> {
    match norm.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    }
}

fn seg_sim(a: &str, b: &str) -> f64 {
    if a == b {
        1.0
    } else if a.to_lowercase() == b.to_lowercase() {
        0.98
    } else {
        score_pair(a, b)
    }
}

/// Ordered segment-subsequence alignment for qualified directory paths,
/// tolerant of inserted/omitted intermediate subdirectories (e.g. `remote/`).
pub(crate) fn score_dir_subsequence(q_norm: &str, c_norm: &str) -> f64 {
    let q_dirs = dir_segments(q_norm);
    let c_dirs = dir_segments(c_norm);
    if q_dirs.is_empty() || c_dirs.is_empty() {
        return 0.0;
    }
    let (m, n) = (q_dirs.len(), c_dirs.len());
    let mut dp = vec![vec![0.0f64; n + 1]; m + 1];
    for i in 1..=m {
        for j in 1..=n {
            let skip = dp[i - 1][j].max(dp[i][j - 1]);
            let sim = seg_sim(q_dirs[i - 1], c_dirs[j - 1]);
            let take = if sim >= 0.45 { dp[i - 1][j - 1] + sim } else { 0.0 };
            dp[i][j] = skip.max(take);
        }
    }
    let aligned_sum = dp[m][n];
    if aligned_sum <= 0.0 {
        return 0.0;
    }
    let (mut i, mut j) = (m, n);
    let (mut first_c, mut matched) = (n, 0usize);
    while i > 0 && j > 0 {
        let sim = seg_sim(q_dirs[i - 1], c_dirs[j - 1]);
        if sim >= 0.45 && (dp[i][j] - (dp[i - 1][j - 1] + sim)).abs() < 1e-9 {
            first_c = j - 1;
            matched += 1;
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    let q_cov = aligned_sum / m as f64;
    let internal_or_tail_extra = n.saturating_sub(first_c).saturating_sub(matched);
    let gap_factor = 1.0 / (1.0 + 0.04 * internal_or_tail_extra as f64 + 0.01 * first_c as f64);
    (q_cov * gap_factor).clamp(0.0, 1.0)
}

pub(crate) fn levenshtein_fallback(
    query: &str,
    candidates: &[String],
    opts: &FuzzyResolveOpts,
) -> Vec<FuzzyMatch> {
    let q_norm = normalize_sep(query);
    let is_qualified = q_norm.contains('/');
    let (q_base, q_stem) = extract_basename_and_stem(&q_norm);
    let q_ext = ext_of(q_base, q_stem);
    let q_low = if is_qualified { q_base.to_lowercase() } else { query.to_lowercase() };
    let q_stem_low = q_stem.to_lowercase();
    let q_len = q_low.chars().count();
    let max_dist = match q_len {
        0 | 1 => 0,
        2 | 3 => 1,
        _ => (q_len / 2).max(2),
    };
    if max_dist == 0 {
        return Vec::new();
    }
    let denom = (q_len.max(max_dist) + 1) as f64;
    let mut hits: Vec<(usize, f64, String)> = candidates
        .iter()
        .filter_map(|c| {
            let norm = normalize_sep(c);
            let (base, stem) = extract_basename_and_stem(&norm);
            let base_low = base.to_lowercase();
            let (d, max_len, limit) = if is_qualified {
                let same_ext = matches!((q_ext, ext_of(base, stem)), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
                let (lhs, rhs) = if same_ext {
                    (&q_stem_low, stem.to_lowercase())
                } else {
                    (&q_low, base_low)
                };
                let lhs_len = lhs.chars().count();
                let lim = if lhs_len <= 3 { 1 } else { (lhs_len / 2).max(2) };
                (edit_distance_with_substring_bonus(lhs, &rhs), lhs_len.max(rhs.chars().count()), lim)
            } else {
                let norm_low = norm.to_lowercase();
                let d_full = edit_distance_with_substring_bonus(&q_low, &norm_low);
                let full_len = q_len.max(norm_low.chars().count());
                let d_base = edit_distance_with_substring_bonus(&q_low, &base_low);
                let base_len = q_len.max(base_low.chars().count());
                if d_base <= d_full { (d_base, base_len, max_dist) } else { (d_full, full_len, max_dist) }
            };
            if d > limit || d >= max_len {
                return None;
            }
            let score = (1.0 - (d as f64 / denom)).clamp(0.0, 0.90);
            (score >= opts.suggest_min_score).then(|| (d, score, c.clone()))
        })
        .collect();
    hits.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    hits.dedup_by(|a, b| a.2 == b.2);
    hits.into_iter()
        .take(opts.max_suggestions)
        .map(|(_, score, target)| FuzzyMatch { target, score })
        .collect()
}
