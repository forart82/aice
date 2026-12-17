use std::collections::{BTreeMap, HashMap};

use crate::count_bpe_tokens;
use crate::schema::IdiomTier;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanConfig {
    pub min_lines: usize,
    pub max_lines: usize,
    pub min_occurrences: usize,
    pub min_tokens_saved_per_occ: usize,
    pub max_candidates: usize,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self { min_lines: 5, max_lines: 25, min_occurrences: 3, min_tokens_saved_per_occ: 15, max_candidates: 12 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdiomLocation {
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdiomCandidate {
    pub suggested_name: String,
    pub template: String,
    pub params: Vec<String>,
    pub line_count: usize,
    pub occurrences: usize,
    pub tokens_saved_per_occ: usize,
    pub total_net_tokens_saved: usize,
    pub suggested_tier: IdiomTier,
    pub locations: Vec<IdiomLocation>,
}

struct WindowSample {
    file: String,
    start_line: usize,
    end_line: usize,
    raw_block: String,
    str_lits: Vec<String>,
}

/// Discovers multi-line boilerplate candidates for `aice analyze`:
/// - `5..=25` lines (configurable)
/// - `>= 3` occurrences across/within project files
/// - `>= 15` real net BPE tokens saved per occurrence
///
/// Automatically abstracts varying string literals into `{p0}`, `{p1}` parameters.
pub fn scan_boilerplate_candidates(files: &[(&str, &str)], cfg: &ScanConfig) -> Vec<IdiomCandidate> {
    let min_l = cfg.min_lines.max(2);
    let max_l = cfg.max_lines.max(min_l);
    let mut groups: HashMap<String, Vec<WindowSample>> = HashMap::new();

    for &(rel_path, content) in files {
        let lines: Vec<&str> = content.lines().collect();
        if lines.len() < min_l {
            continue;
        }
        let trimmed: Vec<&str> = lines.iter().map(|l| l.trim()).collect();
        let norm_lines: Vec<(String, Vec<String>)> = trimmed.iter().map(|l| abstract_strings(l)).collect();

        for start in 0..lines.len() {
            if trimmed[start].is_empty() || is_comment_only(trimmed[start]) {
                continue;
            }
            let max_end = (start + max_l).min(lines.len());
            let mut key = String::new();
            let mut lits = Vec::new();
            let mut non_empty = 0usize;

            for end in start..max_end {
                if end > start { key.push('\n'); }
                key.push_str(&norm_lines[end].0);
                lits.extend(norm_lines[end].1.iter().cloned());
                if !trimmed[end].is_empty() { non_empty += 1; }
                let span_len = end - start + 1;
                if span_len < min_l || non_empty < min_l || trimmed[end].is_empty() {
                    continue;
                }
                groups.entry(key.clone()).or_default().push(WindowSample {
                    file: rel_path.to_string(),
                    start_line: start + 1,
                    end_line: end + 1,
                    raw_block: lines[start..=end].join("\n"),
                    str_lits: lits.clone(),
                });
            }
        }
    }

    let mut raw_cands: Vec<IdiomCandidate> = Vec::new();
    for (skeleton, mut samples) in groups {
        samples.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.start_line.cmp(&b.start_line)));
        let non_overlapping = dedup_same_file_overlaps(samples);
        if non_overlapping.len() < cfg.min_occurrences { continue; }
        let (template, params) = build_parameterized_template(&skeleton, &non_overlapping);
        if params.len() > 4 { continue; }
        let line_count = template.lines().count();
        let avg_raw: usize = non_overlapping.iter().map(|s| count_bpe_tokens(&s.raw_block)).sum::<usize>() / non_overlapping.len();
        let sample_call = if params.is_empty() {
            "$boilerplate()  # [L10-L20]".to_string()
        } else {
            format!("$boilerplate({})  # [L10-L20]", params.join(", "))
        };
        let call_tokens = count_bpe_tokens(&sample_call);
        if avg_raw <= call_tokens { continue; }
        let saved_per_occ = avg_raw - call_tokens;
        if saved_per_occ < cfg.min_tokens_saved_per_occ { continue; }
        let occurrences = non_overlapping.len();
        let suggested_tier = if occurrences >= 5 && saved_per_occ >= 30 { IdiomTier::Pinned } else { IdiomTier::Local };
        let legend_cost = if suggested_tier == IdiomTier::Pinned { 0 } else {
            count_bpe_tokens(&format!("// idioms: $boilerplate({}) = {}", params.join(", "), template.replace('\n', "; ")))
        };
        let gross = saved_per_occ * occurrences;
        if gross <= legend_cost { continue; }
        let locations = non_overlapping.into_iter().map(|s| IdiomLocation { file: s.file, start_line: s.start_line, end_line: s.end_line }).collect();
        let suggested_name = suggest_name_from_template(&template, raw_cands.len() + 1);
        raw_cands.push(IdiomCandidate {
            suggested_name, template, params, line_count, occurrences,
            tokens_saved_per_occ: saved_per_occ, total_net_tokens_saved: gross - legend_cost,
            suggested_tier, locations,
        });
    }

    raw_cands.sort_by(|a, b| {
        b.total_net_tokens_saved.cmp(&a.total_net_tokens_saved)
            .then_with(|| b.line_count.cmp(&a.line_count))
            .then_with(|| a.template.cmp(&b.template))
    });

    let mut selected: Vec<IdiomCandidate> = Vec::new();
    for mut cand in raw_cands {
        if selected.len() >= cfg.max_candidates { break; }
        if selected.iter().any(|kept| locations_subsumed(&cand.locations, &kept.locations)) { continue; }
        let base = cand.suggested_name.clone();
        let mut suffix = 2usize;
        while selected.iter().any(|k| k.suggested_name == cand.suggested_name) {
            cand.suggested_name = format!("{base}{suffix}");
            suffix += 1;
        }
        selected.push(cand);
    }
    selected
}

fn is_comment_only(trimmed: &str) -> bool {
    trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with("/*") || trimmed.starts_with('*')
}

fn abstract_strings(line: &str) -> (String, Vec<String>) {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut lits = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let mut j = i + 1;
            let mut closed = false;
            while j < bytes.len() {
                if bytes[j] == b'\\' && j + 1 < bytes.len() { j += 2; continue; }
                if bytes[j] == b { j += 1; closed = true; break; }
                j += 1;
            }
            if closed {
                lits.push(line[i..j].to_string());
                out.push('\x1f');
                i = j;
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, lits)
}

fn build_parameterized_template(skeleton: &str, samples: &[WindowSample]) -> (String, Vec<String>) {
    let slot_count = samples[0].str_lits.len();
    let mut slot_repl: Vec<String> = Vec::with_capacity(slot_count);
    let mut params: Vec<String> = Vec::new();
    let mut var_slot_map: BTreeMap<Vec<String>, String> = BTreeMap::new();

    for slot in 0..slot_count {
        let vals: Vec<String> = samples.iter().map(|s| s.str_lits[slot].clone()).collect();
        if vals.iter().all(|v| v == &vals[0]) {
            slot_repl.push(vals[0].clone());
        } else if let Some(existing) = var_slot_map.get(&vals) {
            slot_repl.push(format!("{{{existing}}}"));
        } else {
            let pname = format!("p{}", params.len());
            params.push(pname.clone());
            var_slot_map.insert(vals, pname.clone());
            slot_repl.push(format!("{{{pname}}}"));
        }
    }

    let mut template = String::with_capacity(skeleton.len() + 16);
    let mut idx = 0usize;
    for ch in skeleton.chars() {
        if ch == '\x1f' {
            if let Some(r) = slot_repl.get(idx) { template.push_str(r); }
            idx += 1;
        } else {
            template.push(ch);
        }
    }
    (template, params)
}

fn dedup_same_file_overlaps(samples: Vec<WindowSample>) -> Vec<WindowSample> {
    let mut kept: Vec<WindowSample> = Vec::new();
    for s in samples {
        let overlaps = kept.last().is_some_and(|prev| prev.file == s.file && s.start_line <= prev.end_line);
        if !overlaps {
            kept.push(s);
        }
    }
    kept
}

fn locations_subsumed(cand: &[IdiomLocation], kept: &[IdiomLocation]) -> bool {
    let overlap_hits = cand
        .iter()
        .filter(|cl| {
            kept.iter()
                .any(|kl| kl.file == cl.file && cl.start_line <= kl.end_line && kl.start_line <= cl.end_line)
        })
        .count();
    overlap_hits * 2 >= cand.len()
}

fn suggest_name_from_template(template: &str, ordinal: usize) -> String {
    for tok in template.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if tok.len() >= 4
            && !matches!(tok, "if" | "else" | "let" | "const" | "return" | "throw" | "async" | "await" | "true" | "false" | "null" | "None" | "self" | "this")
            && tok.as_bytes()[0].is_ascii_alphabetic()
        {
            return format!("${tok}Block");
        }
    }
    format!("$idiom{ordinal}")
}
