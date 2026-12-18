use std::collections::{BTreeMap, VecDeque};

use aice_aice_ir::DefaultAiceTranspiler;
use aice_ast_engine::EngineRegistry;
use aice_find_engine::WalkedFile;
use aice_lang_registry::{LanguageId, detect_language};

use crate::regex_compile::CompiledPattern;
use crate::render_large_stream::{LineReadStop, for_each_utf8_line};
use crate::search_aice::render_search_hit_body_detailed;
use crate::search_rank::{
    SearchHit, build_rg_baseline, build_windows, finalize_file_score, is_identifier_query,
    is_test_or_mock_path, score_single_line,
};

pub(crate) const MAX_SEARCH_STREAM_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LARGE_SEARCH_LINES: usize = 2_000;
const MAX_LARGE_SEARCH_BYTES: usize = 512 * 1024;

#[derive(Clone)]
pub(crate) enum SearchSource {
    Full(String),
    Sparse {
        lines: BTreeMap<usize, String>,
        char_count: usize,
    },
}

impl SearchSource {
    pub(crate) fn char_count(&self) -> usize {
        match self {
            Self::Full(s) => s.chars().count(),
            Self::Sparse { char_count, .. } => *char_count,
        }
    }

    pub(crate) fn render_body_detailed(
        &self,
        hit: &SearchHit,
        registry: &EngineRegistry,
        transpiler: &DefaultAiceTranspiler,
        line_numbers: bool,
        full_mode: bool,
        compiled: Option<&CompiledPattern>,
    ) -> (String, bool) {
        match self {
            Self::Full(src) => render_search_hit_body_detailed(
                hit, src, registry, transpiler, line_numbers, full_mode, compiled,
            ),
            Self::Sparse { lines, .. } => {
                let mut out = String::new();
                for (wi, &(ws, we)) in hit.windows.iter().enumerate() {
                    if wi > 0 {
                        out.push_str("  ..\n");
                    }
                    for ln in ws..=we {
                        if let Some(txt) = lines.get(&ln) {
                            out.push_str(&format!("  L{ln}: {txt}\n"));
                        }
                    }
                }
                (out, false)
            }
        }
    }

    pub(crate) fn render_raw_body(&self, hit: &SearchHit) -> String {
        let mut out = String::new();
        match self {
            Self::Full(src) => {
                let lines: Vec<&str> = src.lines().collect();
                for (wi, &(ws, we)) in hit.windows.iter().enumerate() {
                    if wi > 0 {
                        out.push_str("  ..\n");
                    }
                    for ln in ws..=we {
                        if let Some(txt) = lines.get(ln.saturating_sub(1)) {
                            out.push_str(&format!("  L{ln}: {txt}\n"));
                        }
                    }
                }
            }
            Self::Sparse { lines, .. } => {
                for (wi, &(ws, we)) in hit.windows.iter().enumerate() {
                    if wi > 0 {
                        out.push_str("  ..\n");
                    }
                    for ln in ws..=we {
                        if let Some(txt) = lines.get(&ln) {
                            out.push_str(&format!("  L{ln}: {txt}\n"));
                        }
                    }
                }
            }
        }
        out
    }
}

pub(crate) fn build_mixed_rg_baseline(
    hits: &[SearchHit],
    sources: &[SearchSource],
    files_with_matches: bool,
) -> String {
    if hits.is_empty() {
        return String::new();
    }
    if sources.iter().all(|s| matches!(s, SearchSource::Full(_))) {
        let fulls: Vec<String> = sources
            .iter()
            .filter_map(|s| match s {
                SearchSource::Full(t) => Some(t.clone()),
                SearchSource::Sparse { .. } => None,
            })
            .collect();
        return build_rg_baseline(hits, &fulls, files_with_matches);
    }
    if files_with_matches {
        let mut out: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
        out.sort();
        return format!("{}\n", out.join("\n"));
    }
    let mut out = Vec::new();
    for (hit, src) in hits.iter().zip(sources.iter()) {
        match src {
            SearchSource::Full(text) => {
                let lines: Vec<&str> = text.lines().collect();
                for (wi, &(ws, we)) in hit.windows.iter().enumerate() {
                    if wi > 0 {
                        out.push("--".to_string());
                    }
                    for ln in ws..=we {
                        if let Some(txt) = lines.get(ln.saturating_sub(1)) {
                            let sep = if hit.matched_lines.contains(&ln) { ':' } else { '-' };
                            out.push(format!("{}{sep}{ln}{sep}{txt}", hit.rel_path));
                        }
                    }
                }
            }
            SearchSource::Sparse { lines, .. } => {
                for (wi, &(ws, we)) in hit.windows.iter().enumerate() {
                    if wi > 0 {
                        out.push("--".to_string());
                    }
                    for ln in ws..=we {
                        if let Some(txt) = lines.get(&ln) {
                            let sep = if hit.matched_lines.contains(&ln) { ':' } else { '-' };
                            out.push(format!("{}{sep}{ln}{sep}{txt}", hit.rel_path));
                        }
                    }
                }
            }
        }
    }
    if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    }
}

pub(crate) fn stream_search_large_file(
    wf: &WalkedFile,
    rel_path: String,
    raw_query: &str,
    compiled: &CompiledPattern,
    ctx: usize,
) -> Option<(SearchHit, SearchSource)> {
    if wf.byte_size > MAX_SEARCH_STREAM_BYTES {
        return None;
    }
    let ident_mode = is_identifier_query(raw_query);
    let is_test = is_test_or_mock_path(&rel_path);
    let mut matched_lines = Vec::new();
    let mut best_tier = 0.0_f64;
    let mut lookback: VecDeque<(usize, String)> = VecDeque::with_capacity(ctx);
    let mut active_until = 0usize;
    let mut stored: BTreeMap<usize, String> = BTreeMap::new();
    let mut stored_bytes = 0usize;
    let mut capped = false;
    let mut head_sample = String::new();

    let res = for_each_utf8_line(&wf.path, &rel_path, |line_no, line| {
        if head_sample.len() < 4096 {
            head_sample.push_str(line);
            head_sample.push('\n');
        }
        if let Some(tier) = score_single_line(line, raw_query, compiled, ident_mode, is_test) {
            if tier > best_tier {
                best_tier = tier;
            }
            if !capped {
                matched_lines.push(line_no);
                while let Some((lb_ln, lb_txt)) = lookback.pop_front() {
                    if stored.len() < MAX_LARGE_SEARCH_LINES && stored_bytes < MAX_LARGE_SEARCH_BYTES {
                        stored_bytes += lb_txt.len();
                        stored.entry(lb_ln).or_insert(lb_txt);
                    } else {
                        capped = true;
                        break;
                    }
                }
                active_until = active_until.max(line_no.saturating_add(ctx));
            }
        }
        if !capped && line_no <= active_until {
            if stored.len() < MAX_LARGE_SEARCH_LINES && stored_bytes < MAX_LARGE_SEARCH_BYTES {
                stored_bytes += line.len();
                stored.entry(line_no).or_insert_with(|| line.to_string());
            } else {
                capped = true;
            }
        } else if ctx > 0 && !capped {
            if lookback.len() == ctx {
                lookback.pop_front();
            }
            lookback.push_back((line_no, line.to_string()));
        }
        !(capped && line_no > active_until)
    });

    let total_lines = match res {
        Ok(n) => n,
        Err(LineReadStop::Binary | LineReadStop::Io(_)) => return None,
    };
    if matched_lines.is_empty() {
        return None;
    }
    let first_line = *matched_lines.first().unwrap_or(&1);
    let score = finalize_file_score(&rel_path, raw_query, ident_mode, is_test, best_tier, first_line);
    let windows = build_windows(&matched_lines, total_lines.max(1), ctx);
    let lang = if wf.language != LanguageId::PlainText {
        wf.language
    } else {
        detect_language(&wf.path, &head_sample)
    };
    let char_count = stored.values().map(|s| s.chars().count() + 1).sum();
    Some((
        SearchHit {
            rel_path,
            abs_path: wf.path.clone(),
            lang,
            score,
            matched_lines,
            windows,
        },
        SearchSource::Sparse { lines: stored, char_count },
    ))
}
