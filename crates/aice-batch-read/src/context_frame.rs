use std::collections::HashSet;

use aice_ast_engine::dep_graph::{CallerHit, UseHit};
use aice_ast_engine::git_meta::{GitCommitSummary, GitMetaReport, HIGH_CHURN_THRESHOLD};
use aice_lang_registry::{DepKind, LanguageId, SiblingHit, SymbolKind, SymbolNode};

pub const MAX_USES: usize = 4;
pub const MAX_USED_BY: usize = 4;
pub const MAX_ALSO_IN: usize = 5;
pub const MAX_GIT_SUBJECT_CHARS: usize = 52;
pub const MAX_EXPANDED_GIT_COMMITS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameHeaderKind {
    SearchHit { rank: usize, score: usize },
    ReadTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationItem {
    pub target: String,
    pub tag: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextFrameData {
    pub path: String,
    pub line_range: Option<(usize, usize)>,
    pub lang: Option<String>,
    pub symbol: Option<String>,
    pub git: Option<GitMetaReport>,
    pub expand_git_history: bool,
    pub uses: Vec<RelationItem>,
    pub uses_overflow: usize,
    pub used_by: Vec<RelationItem>,
    pub used_by_overflow: usize,
    pub also_in: Vec<SiblingHit>,
    pub also_in_overflow: usize,
    pub idioms_legend: Option<String>,
    pub ir_shorthand: bool,
}

pub fn lang_frame_name(lang: LanguageId) -> Option<String> {
    (lang != LanguageId::PlainText).then(|| lang.canonical_name().to_string())
}

pub fn format_symbol_label(sym: &SymbolNode) -> String {
    let qn = if sym.qualified_name.is_empty() { sym.name.as_str() } else { sym.qualified_name.as_str() };
    match sym.kind {
        SymbolKind::Function | SymbolKind::Method => format!("fn {qn}"),
        SymbolKind::Class => format!("class {qn}"),
        SymbolKind::Struct => format!("struct {qn}"),
        SymbolKind::Interface => format!("interface {qn}"),
        SymbolKind::Trait => format!("trait {qn}"),
        SymbolKind::Enum => format!("enum {qn}"),
        SymbolKind::Block if qn.starts_with("block:") => qn.to_string(),
        SymbolKind::Block => format!("block:{}", sym.name),
        SymbolKind::Table => format!("table {qn}"),
        SymbolKind::View => format!("view {qn}"),
        SymbolKind::Query => format!("query {qn}"),
        _ => qn.to_string(),
    }
}

pub fn truncate_subject(raw: &str, max_chars: usize) -> String {
    let clean = raw.replace(['\r', '\n'], " ");
    let trimmed = clean.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{prefix}...")
}

pub fn format_relation_item(item: &RelationItem) -> String {
    match item.tag.as_deref().filter(|t| !t.is_empty()) {
        Some(tag) => format!("{} [{tag}]", item.target),
        None => item.target.clone(),
    }
}

pub fn render_minimal_slice_header(data: &ContextFrameData) -> String {
    let minimal = ContextFrameData {
        path: data.path.clone(),
        line_range: data.line_range,
        lang: data.lang.clone(),
        idioms_legend: data.idioms_legend.clone(),
        ir_shorthand: data.ir_shorthand,
        ..ContextFrameData::default()
    };
    render_context_frame_header(&minimal, FrameHeaderKind::ReadTarget)
}

pub fn render_context_frame_header(data: &ContextFrameData, kind: FrameHeaderKind) -> String {
    let mut out = match kind {
        FrameHeaderKind::SearchHit { rank, score } => format!("// #{rank} [score={score}] {}", data.path),
        FrameHeaderKind::ReadTarget => format!("// file: {}", data.path),
    };
    if let Some((s, e)) = data.line_range {
        out.push_str(&format!(" [L{s}-L{e}]"));
    }
    match (
        data.lang.as_deref().filter(|s| !s.is_empty()),
        data.symbol.as_deref().filter(|s| !s.is_empty()),
    ) {
        (Some(l), Some(sym)) => out.push_str(&format!(" ({l}, {sym})")),
        (Some(l), None) => out.push_str(&format!(" ({l})")),
        (None, Some(sym)) => out.push_str(&format!(" ({sym})")),
        (None, None) => {}
    }
    if data.ir_shorthand {
        out.push_str(" [ir:read-only]");
    }
    out.push('\n');

    out.push_str(&render_compact_meta_lines(data));

    if let Some(legend) = data.idioms_legend.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !legend.starts_with("// idioms:") {
            out.push_str("// idioms: ");
        }
        out.push_str(legend);
        out.push('\n');
    }
    out
}

pub(crate) fn render_compact_meta_lines(data: &ContextFrameData) -> String {
    let mut out = String::new();
    if let Some(git) = &data.git {
        render_git_lines(&mut out, git, data.line_range, data.expand_git_history);
    }
    render_relations_line(&mut out, data);
    render_also_in_line(&mut out, data);
    out
}

fn format_commit_core(c: &GitCommitSummary) -> String {
    let subj = truncate_subject(&c.subject, MAX_GIT_SUBJECT_CHARS);
    let trimmed = c.author.trim().trim_start_matches('@');
    let author = if trimmed.is_empty() { "@unknown".to_string() } else { format!("@{trimmed}") };
    format!("{} {} {} \"{}\"", c.hash, c.age, author, subj)
}

fn render_git_lines(
    out: &mut String,
    report: &GitMetaReport,
    line_range: Option<(usize, usize)>,
    expand_history: bool,
) {
    if expand_history && report.file_churn_30d >= HIGH_CHURN_THRESHOLD && !report.history.is_empty() {
        match line_range {
            Some((s, e)) => out.push_str(&format!("// git (L{s}-L{e}, churn: {}/30d):\n", report.file_churn_30d)),
            None => out.push_str(&format!("// git (churn: {}/30d):\n", report.file_churn_30d)),
        }
        let mut idx = 1usize;
        if report.latest.dirty {
            out.push_str(&format!("//   {idx}. {}\n", format_commit_core(&report.latest)));
            idx += 1;
        }
        for c in report.history.iter().take(MAX_EXPANDED_GIT_COMMITS.saturating_sub(idx - 1)) {
            out.push_str(&format!("//   {idx}. {}\n", format_commit_core(c)));
            idx += 1;
        }
        return;
    }

    let core = format_commit_core(&report.latest);
    let suffix = match (report.latest.line, report.file_churn_30d >= 2) {
        (Some(ln), true) => format!(" (L{ln}; churn: {}/30d)", report.file_churn_30d),
        (Some(ln), false) => format!(" (L{ln})"),
        (None, true) => format!(" (churn: {}/30d)", report.file_churn_30d),
        (None, false) => String::new(),
    };
    out.push_str(&format!("// git: {core}{suffix}\n"));
}

fn format_capped_relations(items: &[RelationItem], cap: usize, extra_overflow: usize) -> String {
    let shown: Vec<String> = items.iter().take(cap).map(format_relation_item).collect();
    let overflow = items.len().saturating_sub(cap) + extra_overflow;
    if overflow > 0 {
        format!("{}, (+{overflow} more)", shown.join(", "))
    } else {
        shown.join(", ")
    }
}

fn render_relations_line(out: &mut String, data: &ContextFrameData) {
    match (!data.uses.is_empty(), !data.used_by.is_empty()) {
        (true, true) => out.push_str(&format!(
            "// uses: {} | used-by: {}\n",
            format_capped_relations(&data.uses, MAX_USES, data.uses_overflow),
            format_capped_relations(&data.used_by, MAX_USED_BY, data.used_by_overflow),
        )),
        (true, false) => out.push_str(&format!(
            "// uses: {}\n",
            format_capped_relations(&data.uses, MAX_USES, data.uses_overflow),
        )),
        (false, true) => out.push_str(&format!(
            "// used-by: {}\n",
            format_capped_relations(&data.used_by, MAX_USED_BY, data.used_by_overflow),
        )),
        (false, false) => {}
    }
}

fn render_also_in_line(out: &mut String, data: &ContextFrameData) {
    if data.also_in.is_empty() {
        return;
    }
    let total = data.also_in.len() + data.also_in_overflow;
    let shown: Vec<String> = data
        .also_in
        .iter()
        .take(MAX_ALSO_IN)
        .map(|h| format!("{}:L{} [{}]", h.path, h.line.max(1), h.format_tag()))
        .collect();
    let overflow = data.also_in.len().saturating_sub(MAX_ALSO_IN) + data.also_in_overflow;
    if overflow > 0 {
        out.push_str(&format!("// also-in ({total}): {}, (+{overflow} more)\n", shown.join(", ")));
    } else {
        out.push_str(&format!("// also-in ({total}): {}\n", shown.join(", ")));
    }
}

pub fn callers_to_relations(
    hits: &[CallerHit],
    focal_var_hint: Option<&str>,
) -> (Vec<RelationItem>, usize) {
    let clean_hint = focal_var_hint.map(|s| s.trim_start_matches('$'));
    let mut items = Vec::with_capacity(hits.len());
    let mut seen = HashSet::new();
    for hit in hits {
        let target = match hit.call_lines.first().copied().filter(|&l| l > 0) {
            Some(ln) => format!("{}:L{ln}", hit.caller_path),
            None => hit.caller_path.clone(),
        };
        let tag = match hit.bridge_tool {
            Some("symfony-twig") => {
                let picked = clean_hint
                    .and_then(|h| hit.imported_symbols.iter().find(|s| s.eq_ignore_ascii_case(h)))
                    .or_else(|| hit.imported_symbols.first());
                Some(match picked {
                    Some(v) => format!("symfony-twig:${}", v.trim_start_matches('$')),
                    None => "symfony-twig".to_string(),
                })
            }
            Some(other) => Some(other.to_string()),
            None => None,
        };
        if seen.insert((target.clone(), tag.clone())) {
            items.push(RelationItem { target, tag });
        }
    }
    let overflow = items.len().saturating_sub(MAX_USED_BY);
    items.truncate(MAX_USED_BY);
    (items, overflow)
}

pub fn uses_to_relations(
    hits: &[UseHit],
    used_by_paths: &HashSet<String>,
) -> (Vec<RelationItem>, usize) {
    let mut items = Vec::with_capacity(hits.len());
    let mut seen = HashSet::new();
    for hit in hits {
        if hit.kind == DepKind::TemplateRender && used_by_paths.contains(&hit.target_path) {
            continue;
        }
        let (target, tag) = if hit.kind == DepKind::TemplateRender {
            (hit.target_path.clone(), Some("symfony-render".to_string()))
        } else if let Some(tool) = hit.bridge_tool {
            let tgt = if matches!(tool, "prisma-client" | "sql-query" | "graphql")
                && let Some(sym) = hit.symbols.first()
            {
                format!("{}:{sym}", hit.target_path)
            } else {
                hit.target_path.clone()
            };
            (tgt, Some(tool.to_string()))
        } else {
            let tgt = match hit.symbols.first().filter(|s| !s.is_empty() && *s != "*") {
                Some(sym) => format!("{}:{sym}", hit.target_path),
                None => hit.target_path.clone(),
            };
            (tgt, None)
        };
        if seen.insert((target.clone(), tag.clone())) {
            items.push(RelationItem { target, tag });
        }
    }
    let overflow = items.len().saturating_sub(MAX_USES);
    items.truncate(MAX_USES);
    (items, overflow)
}
