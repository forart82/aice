use std::collections::HashSet;

use aice_ast_engine::git_meta::{
    GitCommitSummary, GitMetaReport, HIGH_CHURN_THRESHOLD, blame_line_span, file_churn_and_latest,
    focused_symbol_git_meta, is_file_dirty,
};
use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{Governed, ReadOp};
use aice_lang_registry::{LanguageId, SymbolKind, SymbolNode};

use crate::context_frame::{
    ContextFrameData, FrameHeaderKind, format_symbol_label, lang_frame_name,
    render_context_frame_header, render_minimal_slice_header,
};
use crate::enrich_ctx::WorkspaceEnrichCtx;
use crate::gitignore::{filter_walk_output, to_rel_posix};
use crate::matcher::ResolvedTarget;
use crate::selector::{ParsedTargetSpec, TargetSelector};

pub(crate) const TIGHT_BUDGET_MIN_HEADER_TOKENS: usize = 40;

#[derive(Debug, Default)]
pub(crate) struct ReadTargetMeta {
    pub focused_symbol: Option<SymbolNode>,
    pub line_range: Option<(usize, usize)>,
    pub folded_idioms: Vec<String>,
    pub idioms_legend: Option<String>,
    pub emitted_ir: bool,
}

impl ReadTargetMeta {
    pub(crate) fn record_fold(&mut self, legend: Option<String>, folded: Vec<String>) {
        if let Some(leg) = legend {
            let clean = leg.strip_prefix("// idioms:").map(str::trim).unwrap_or(leg.trim());
            if !clean.is_empty() {
                match self.idioms_legend.as_mut() {
                    Some(existing) if !existing.contains(clean) => {
                        existing.push_str(" | ");
                        existing.push_str(clean);
                    }
                    None => self.idioms_legend = Some(format!("// idioms: {clean}")),
                    _ => {}
                }
            }
        }
        for name in folded {
            if !self.folded_idioms.contains(&name) {
                self.folded_idioms.push(name);
            }
        }
    }
}

pub(crate) fn is_line_range_only(target: &ResolvedTarget) -> bool {
    !target.spec.selectors.is_empty()
        && target
            .spec
            .selectors
            .iter()
            .all(|s| matches!(s, TargetSelector::LineRange { .. }))
}

pub(crate) fn header_includes_lang(lang: LanguageId, op: &ReadOp) -> bool {
    !op.raw
        && lang != LanguageId::PlainText
        && !op.max_tokens.is_some_and(|mt| mt <= TIGHT_BUDGET_MIN_HEADER_TOKENS)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_read_header(
    target: &ResolvedTarget,
    lang: LanguageId,
    total_lines: usize,
    syms: &[SymbolNode],
    meta: &ReadTargetMeta,
    op: &ReadOp,
    is_single_target: bool,
    enrich: Option<&mut WorkspaceEnrichCtx>,
) -> String {
    let minimal = op.raw || op.max_tokens.is_some_and(|mt| mt <= TIGHT_BUDGET_MIN_HEADER_TOKENS);
    if minimal {
        return with_fuzzy_note(format!("// file: {}\n", target.rel_path), target);
    }

    // Rule 04/06 minimal framing gate on explicit `:Lstart-Lend` slices: 1-line anchor only.
    if !op.outline && !op.outline_target && is_line_range_only(target) {
        if lang == LanguageId::PlainText && meta.idioms_legend.is_none() {
            return with_fuzzy_note(format!("// file: {}\n", target.rel_path), target);
        }
        let frame = ContextFrameData {
            path: target.rel_path.clone(),
            line_range: (target.spec.selectors.len() == 1).then_some(meta.line_range).flatten(),
            lang: lang_frame_name(lang), idioms_legend: meta.idioms_legend.clone(),
            ir_shorthand: meta.emitted_ir, ..ContextFrameData::default()
        };
        return with_fuzzy_note(render_minimal_slice_header(&frame), target);
    }

    if !op.outline
        && !op.outline_target
        && lang == LanguageId::PlainText
        && meta.focused_symbol.is_none()
        && meta.idioms_legend.is_none()
    {
        return with_fuzzy_note(format!("// file: {}\n", target.rel_path), target);
    }

    let line_range = if target.spec.selectors.len() == 1 && meta.line_range.is_some() {
        meta.line_range
    } else if lang != LanguageId::PlainText && total_lines > 0 {
        Some((1, total_lines))
    } else {
        None
    };

    let single_sel = target.spec.selectors.len() == 1;
    let is_sym_sel = single_sel
        && matches!(
            target.spec.selectors[0],
            TargetSelector::Symbol(_) | TargetSelector::IntraBlock(_)
        );
    let focused_single_symbol = is_single_target && !target.is_expanded && is_sym_sel;
    let display_sym = single_sel.then(|| meta.focused_symbol.clone()).flatten();

    let mut frame = ContextFrameData {
        path: target.rel_path.clone(),
        line_range,
        lang: lang_frame_name(lang),
        symbol: display_sym.as_ref().map(format_symbol_label),
        idioms_legend: meta.idioms_legend.clone(),
        ir_shorthand: meta.emitted_ir,
        ..ContextFrameData::default()
    };

    if let Some(ctx) = enrich && !ctx.is_expired() {
        let (mut git, expand_hist) =
            query_read_git(ctx, &target.rel_path, line_range, focused_single_symbol, total_lines);
        if !focused_single_symbol && total_lines <= 80 && let Some(g) = git.as_mut() {
            g.latest.subject = crate::context_frame::truncate_subject(
                &g.latest.subject,
                crate::read_header_cap::SMALL_FILE_GIT_SUBJECT_CHARS,
            );
        }
        frame.git = git;
        frame.expand_git_history = expand_hist;

        let rel_sym = display_sym.as_ref().or_else(|| primary_file_symbol(&target.rel_path, syms));
        let rels = ctx.query_relations_and_siblings(
            &target.rel_path,
            lang,
            rel_sym,
            None,
            &meta.folded_idioms,
            line_range,
        );
        frame.uses = rels.uses;
        frame.uses_overflow = rels.uses_overflow;
        frame.used_by = rels.used_by;
        frame.used_by_overflow = rels.used_by_overflow;
        frame.also_in = rels.also_in;
        frame.also_in_overflow = rels.also_in_overflow;
    }

    let hdr = render_context_frame_header(&frame, FrameHeaderKind::ReadTarget);
    with_fuzzy_note(hdr, target)
}

fn with_fuzzy_note(mut hdr: String, target: &ResolvedTarget) -> String {
    if let Some(note) = &target.fuzzy_note {
        hdr.push_str(note);
    }
    hdr
}

fn uncommitted_dirty_report() -> GitMetaReport {
    GitMetaReport {
        latest: GitCommitSummary {
            hash: "dirty".into(), age: "uncommitted".into(), author: "local".into(),
            subject: "uncommitted changes".into(), line: None, dirty: true,
        },
        file_churn_30d: 0,
        history: Vec::new(),
    }
}

fn query_read_git(
    enrich: &WorkspaceEnrichCtx,
    rel_path: &str,
    line_range: Option<(usize, usize)>,
    focused_single_symbol: bool,
    total_lines: usize,
) -> (Option<GitMetaReport>, bool) {
    if !enrich.has_git {
        return (None, false);
    }
    let Some(budget) = enrich.effective_git_budget() else {
        return (None, false);
    };
    if focused_single_symbol && let Some((s, e)) = line_range {
        let mut report = focused_symbol_git_meta(&enrich.project_root, rel_path, s, e, &budget);
        if report.is_none() && is_file_dirty(&enrich.project_root, rel_path, &budget) {
            report = Some(uncommitted_dirty_report());
        }
        let expand = report
            .as_ref()
            .is_some_and(|r| r.file_churn_30d >= HIGH_CHURN_THRESHOLD && !r.history.is_empty());
        return (report.filter(read_git_worth_showing), expand);
    }
    let mut report = file_churn_and_latest(&enrich.project_root, rel_path, &budget);
    // Quiet (< 2 commits) files: fast `git status --porcelain -- <rel>` (~2ms, 0B on clean)
    // avoids whole-file `git blame` unless the working tree is actually dirty.
    let file_dirty = !report.as_ref().is_some_and(read_git_worth_showing)
        && is_file_dirty(&enrich.project_root, rel_path, &budget);
    if file_dirty {
        let dirty_blame = (report.is_some() && total_lines > 0)
            .then(|| blame_line_span(&enrich.project_root, rel_path, 1, total_lines, &budget))
            .flatten()
            .filter(|b| b.dirty);
        let latest = dirty_blame.unwrap_or_else(|| uncommitted_dirty_report().latest);
        match report.as_mut() {
            Some(r) => r.latest = latest,
            None => report = Some(GitMetaReport { latest, file_churn_30d: 0, history: Vec::new() }),
        }
    }
    (report.filter(|r| file_dirty || read_git_worth_showing(r)), false)
}

/// Rule 6 hybrid git on `read`: only high-churn (`>= 2` commits / 30d) or dirty files carry `// git:`
/// (`search` always does); 1-commit clean files stay free of git token noise.
fn read_git_worth_showing(r: &GitMetaReport) -> bool {
    r.file_churn_30d >= READ_GIT_MIN_CHURN || r.latest.dirty
}

const READ_GIT_MIN_CHURN: usize = 2;

fn primary_file_symbol<'a>(rel_path: &str, syms: &'a [SymbolNode]) -> Option<&'a SymbolNode> {
    let fname = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let stem = fname.split('.').next().unwrap_or(fname);
    if stem.len() < 2 {
        return None;
    }
    syms.iter().find(|s| {
        s.name.eq_ignore_ascii_case(stem)
            && matches!(
                s.kind,
                SymbolKind::Class | SymbolKind::Struct | SymbolKind::Interface
                    | SymbolKind::Trait | SymbolKind::Enum | SymbolKind::Function
            )
    })
}

pub(crate) fn expand_directory_targets(
    governed: &Governed,
    targets: Vec<ResolvedTarget>,
    op: &ReadOp,
) -> Vec<ResolvedTarget> {
    let mut out = Vec::new();
    let mut seen_dirs: HashSet<String> = HashSet::new();
    let mut dir_files: HashSet<String> = HashSet::new();
    let root = governed.project_root();

    for t in targets {
        if !t.is_dir {
            out.push(t);
            continue;
        }
        if !seen_dirs.insert(t.rel_path.clone()) {
            continue;
        }
        if crate::dir_listing::should_keep_dir_as_listing(&t, op) {
            out.push(t);
            continue;
        }
        let opts = FindWalkOpts {
            include_binary: false,
            measure_lines: false,
            explicit_targets: vec![t.rel_path.clone()],
            walk_project_root_if_untargeted: false,
            ..FindWalkOpts::default()
        };
        if let Ok(mut walk) = walk_governed_with_opts(governed, &opts) {
            filter_walk_output(governed, &mut walk, &[]);
            for f in walk.files {
                let rel = to_rel_posix(root, &f.path);
                if dir_files.insert(rel.clone()) {
                    out.push(ResolvedTarget {
                        spec: ParsedTargetSpec { file_path: rel.clone(), selectors: t.spec.selectors.clone() },
                        canonical: f.path, rel_path: rel, is_dir: false, is_binary: f.is_binary,
                        fuzzy_note: None, is_expanded: false,
                    });
                }
            }
        }
    }
    out
}
