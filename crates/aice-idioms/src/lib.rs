pub mod expand;
pub mod fold;
mod json_mini;
mod lexer_util;
pub mod scan;
pub mod schema;
mod schema_parse;
mod template;

use std::collections::BTreeMap;

pub use expand::{ExpandResult, expand_idioms};
pub use fold::{COMPACTION_REEMIT_BYTES, FoldOpts, FoldResult, fold_text};
pub use scan::{IdiomCandidate, IdiomLocation, ScanConfig, scan_boilerplate_candidates};
pub use schema::{
    IdiomKind, IdiomParam, IdiomSet, IdiomTier, ProjectIdiomDefinition, infer_params_from_template,
    load_project_idioms, merge_idiom_sets, normalize_idiom_name, parse_idioms_json,
    parse_legacy_config_idioms,
};

/// Exact BPE token count (`cl100k_base`) used for Rule 2 break-even gating and scanner ranking.
pub fn count_bpe_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    bpe_openai::cl100k_base().count(text)
}

/// Deterministic FNV-1a 64-bit hash used for Tier-B idiom change/compaction detection.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Formats Tier-A pinned idioms into a compact prefix table (e.g. `<= 150` BPE tokens)
/// for `AGENTS.md` (`rules_markdown.rs`) and MCP `InitializeResult.instructions`.
pub fn format_pinned_idiom_table(idioms: &IdiomSet, max_bpe_tokens: usize) -> Option<String> {
    if !idioms.enabled || max_bpe_tokens == 0 {
        return None;
    }
    let mut pinned = idioms.pinned();
    if pinned.is_empty() {
        return None;
    }
    pinned.sort_by(|a, b| {
        b.net_token_savings
            .cmp(&a.net_token_savings)
            .then_with(|| b.occurrences.cmp(&a.occurrences))
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut out = String::from("## Pinned Project Idioms (auto-expanded on splice)\n");
    if count_bpe_tokens(&out) >= max_bpe_tokens {
        return None;
    }
    let mut added = 0usize;
    for def in pinned.into_iter().take(8) {
        let summary = def
            .description
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!("{} — {}", def.signature(), s.trim()))
            .unwrap_or_else(|| def.compact_legend_entry());
        let candidate = format!("{out}- `{summary}`\n");
        if count_bpe_tokens(&candidate) <= max_bpe_tokens {
            out = candidate;
            added += 1;
            continue;
        }
        if let Some(fitted) = fit_truncated_bullet(&out, &summary, max_bpe_tokens) {
            out = fitted;
            added += 1;
        }
        break;
    }
    (added > 0).then_some(out)
}

fn fit_truncated_bullet(prefix: &str, summary: &str, max_bpe_tokens: usize) -> Option<String> {
    let chars: Vec<char> = summary.chars().collect();
    let (mut lo, mut hi, mut best) = (1usize, chars.len(), None);
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let cut: String = chars[..mid].iter().collect();
        let cand = format!("{prefix}- `{cut}...`\n");
        if count_bpe_tokens(&cand) <= max_bpe_tokens {
            best = Some(cand);
            lo = mid + 1;
        } else {
            if mid == 0 { break; }
            hi = mid - 1;
        }
    }
    best
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdiomOccurrence {
    pub idiom_name: String,
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
    pub args: Vec<String>,
}

/// Indexes every matching idiom occurrence across workspace files so `aice-batch-read`
/// can surface parallel idiom call sites inside `also-in`.
pub fn index_idiom_occurrences(
    files: &[(&str, &str)],
    idioms: &IdiomSet,
) -> BTreeMap<String, Vec<IdiomOccurrence>> {
    let mut index: BTreeMap<String, Vec<IdiomOccurrence>> = BTreeMap::new();
    if !idioms.enabled || idioms.idioms.is_empty() {
        return index;
    }
    for &(rel_path, content) in files {
        let lines: Vec<&str> = content.lines().collect();
        let lang = infer_lang_from_path(rel_path);
        for def in &idioms.idioms {
            if !def.matches_lang(lang) {
                continue;
            }
            for m in template::find_template_matches(&lines, &def.template, &def.params, lang) {
                index.entry(def.name.clone()).or_default().push(IdiomOccurrence {
                    idiom_name: def.name.clone(),
                    file: rel_path.to_string(),
                    start_line: m.start_idx + 1,
                    end_line: m.end_idx + 1,
                    args: m.args,
                });
            }
        }
    }
    for list in index.values_mut() {
        list.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.start_line.cmp(&b.start_line)));
    }
    index
}

/// Returns up to `max_results` sibling occurrences of `idiom_name` outside the focal file/span,
/// plus the overflow count (`+N more`) for `also-in` formatting.
pub fn find_sibling_idiom_occurrences(
    index: &BTreeMap<String, Vec<IdiomOccurrence>>,
    idiom_name: &str,
    exclude_file: &str,
    exclude_span: Option<(usize, usize)>,
    max_results: usize,
) -> (Vec<IdiomOccurrence>, usize) {
    let norm = normalize_idiom_name(idiom_name);
    let Some(list) = index.get(&norm) else {
        return (Vec::new(), 0);
    };
    let filtered: Vec<IdiomOccurrence> = list
        .iter()
        .filter(|occ| {
            if occ.file != exclude_file {
                return true;
            }
            match exclude_span {
                Some((s, e)) => !(occ.start_line <= e && s <= occ.end_line),
                None => false,
            }
        })
        .cloned()
        .collect();
    let overflow = filtered.len().saturating_sub(max_results);
    (filtered.into_iter().take(max_results).collect(), overflow)
}

fn infer_lang_from_path(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some("rust"),
        "go" => Some("go"),
        "php" => Some("php"),
        "py" => Some("python"),
        "ts" | "tsx" => Some("typescript"),
        "js" | "jsx" => Some("javascript"),
        "java" => Some("java"),
        "kt" => Some("kotlin"),
        "cs" => Some("csharp"),
        "cpp" | "cc" | "hpp" => Some("cpp"),
        "c" | "h" => Some("c"),
        "rb" => Some("ruby"),
        "dart" => Some("dart"),
        "twig" => Some("twig"),
        _ => None,
    }
}
