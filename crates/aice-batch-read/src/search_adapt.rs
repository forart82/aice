use crate::budget::{DEFAULT_MCP_MULTI_BYTE_BUDGET, count_cl100k_exact};
use crate::context_frame::ContextFrameData;
use crate::search::SearchParams;
use crate::search_enrich::EnrichedSearchHit;
use crate::search_large::SearchSource;
use crate::search_rank::SearchHit;

const MAX_COMPACT_LINES_PER_FILE: usize = 4;
const MAX_COMPACT_LINE_CHARS: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchDensityTier {
    Rich,
    Compact,
    FileListSummary,
}

pub(crate) fn choose_density_tier(hit_count: usize, params: &SearchParams<'_>) -> SearchDensityTier {
    if params.files_with_matches
        || params.raw
        || params.full
        || params.json
        || params.context_lines.is_some()
    {
        return SearchDensityTier::Rich;
    }
    if hit_count <= 5 {
        SearchDensityTier::Rich
    } else if hit_count <= 20 {
        SearchDensityTier::Compact
    } else {
        SearchDensityTier::FileListSummary
    }
}

fn format_hit_count(n: usize) -> String {
    if n == 1 {
        "1 hit".to_string()
    } else {
        format!("{n} hits")
    }
}

fn trim_line_preview(raw: &str) -> String {
    let t = raw.trim();
    if t.chars().count() <= MAX_COMPACT_LINE_CHARS {
        t.to_string()
    } else {
        let cut: String = t.chars().take(MAX_COMPACT_LINE_CHARS).collect();
        format!("{cut}...")
    }
}

fn render_compact_lines(hit: &SearchHit, src: &SearchSource) -> String {
    let mut out = String::new();
    let total = hit.matched_lines.len();
    match src {
        SearchSource::Full(text) => {
            let lines: Vec<&str> = text.lines().collect();
            for &ln in hit.matched_lines.iter().take(MAX_COMPACT_LINES_PER_FILE) {
                if let Some(txt) = lines.get(ln.saturating_sub(1)) {
                    out.push_str(&format!("  L{ln}: {}\n", trim_line_preview(txt)));
                }
            }
        }
        SearchSource::Sparse { lines, .. } => {
            for &ln in hit.matched_lines.iter().take(MAX_COMPACT_LINES_PER_FILE) {
                if let Some(txt) = lines.get(&ln) {
                    out.push_str(&format!("  L{ln}: {}\n", trim_line_preview(txt)));
                }
            }
        }
    }
    if total > MAX_COMPACT_LINES_PER_FILE {
        out.push_str(&format!("  .. (+{} more matches)\n", total - MAX_COMPACT_LINES_PER_FILE));
    }
    out
}

pub(crate) fn render_compact_hits(
    hits: &[SearchHit],
    sources: &[SearchSource],
) -> Vec<EnrichedSearchHit> {
    hits.iter()
        .zip(sources.iter())
        .enumerate()
        .map(|(idx, (hit, src))| {
            let rank = idx + 1;
            let score = hit.score.round().max(0.0) as usize;
            let line_range = hit
                .windows
                .first()
                .zip(hit.windows.last())
                .map(|(&(s, _), &(_, e))| (s, e));
            let code = render_compact_lines(hit, src);
            let count_lbl = format_hit_count(hit.matched_lines.len());
            let rendered = format!("// #{rank} [score={score}] {} ({count_lbl})\n{code}", hit.rel_path);
            let frame = ContextFrameData {
                path: hit.rel_path.clone(),
                line_range,
                ..ContextFrameData::default()
            };
            EnrichedSearchHit { hit_idx: idx, rank, score, frame, code, rendered }
        })
        .collect()
}

pub(crate) fn render_adaptive_file_list(
    hits: &[SearchHit],
    sources: &[SearchSource],
    pattern: &str,
    token_budget: usize,
) -> (String, Vec<String>, String, usize) {
    let total = hits.len();
    let header = format!(
        "// [auto: {total} matching files (>20) — showing ranked file list with hit counts; narrow pattern or pass a path for snippets]\n"
    );
    if token_budget == 0 {
        let notice = format!(
            "// +{total} more matching files — next: aice search \"{pattern}\" {}\n",
            hits[0].rel_path
        );
        return (notice, Vec::new(), String::new(), 0);
    }

    let max_bytes = DEFAULT_MCP_MULTI_BYTE_BUDGET;
    let mut out = header;
    let mut kept = Vec::new();
    let mut included_chars = 0usize;

    for (idx, (hit, src)) in hits.iter().zip(sources.iter()).enumerate() {
        let line = format!("{} ({})\n", hit.rel_path, format_hit_count(hit.matched_lines.len()));
        let rem_after = total.saturating_sub(idx + 1);
        let footer_reserve = if rem_after > 0 { 96 } else { 0 };
        let cand_len = out.len() + line.len();
        if cand_len + footer_reserve > max_bytes || count_cl100k_exact(&format!("{out}{line}")) > token_budget {
            let rem = total.saturating_sub(idx);
            let long_footer = format!(
                "// +{rem} more matching files — next: aice search \"{pattern}\" {}\n",
                hit.rel_path
            );
            let short_footer = format!("// +{rem} more\n");
            for f in [long_footer, short_footer] {
                if out.len() + f.len() <= max_bytes && count_cl100k_exact(&format!("{out}{f}")) <= token_budget {
                    out.push_str(&f);
                    break;
                }
            }
            break;
        }
        out.push_str(&line);
        kept.push(hit.rel_path.clone());
        included_chars += src.char_count();
    }

    let baseline = if kept.is_empty() {
        String::new()
    } else {
        format!("{}\n", kept.join("\n"))
    };
    (out, kept, baseline, included_chars)
}
