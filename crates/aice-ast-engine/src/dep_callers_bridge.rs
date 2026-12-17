//! Cross-language & schema bridge caller resolution (PHP<->Twig, HTML, Prisma, GraphQL, SQL).

use std::path::Path;

use aice_lang_registry::{DepEdge, DepKind, LanguageFamily, LanguageId};

use crate::dep_callers_scan::{contains_word, push_unique_sym};
use crate::dep_graph::{CallerHit, FileDepInput};
use crate::dep_resolve::{ResolveOutcome, WorkspaceIndex, resolve_dep_edges};

pub(crate) fn parse_edge_line(source: &str) -> Option<usize> {
    let tail = source.rsplit(':').next()?;
    let digits = tail.strip_prefix('L')?;
    digits.parse::<usize>().ok().filter(|&n| n > 0)
}

pub(crate) fn select_bridge_tool(
    matched_edges: &[&DepEdge],
    target_lang: LanguageId,
) -> Option<&'static str> {
    for e in matched_edges {
        if e.kind == DepKind::TemplateRender {
            return Some("symfony-render");
        }
        if let Some(tool) = e.bridge_tool {
            return Some(tool);
        }
    }
    if matches!(target_lang.family(), LanguageFamily::Database | LanguageFamily::Query) {
        return Some(match target_lang {
            LanguageId::Prisma => "prisma-client",
            LanguageId::GraphQl => "graphql",
            _ => "sql-query",
        });
    }
    None
}

pub(crate) fn is_bridge_or_markup_lang(lang: LanguageId) -> bool {
    matches!(
        lang,
        LanguageId::Twig
            | LanguageId::Html
            | LanguageId::Prisma
            | LanguageId::GraphQl
            | LanguageId::Cypher
            | LanguageId::AnsiSql
            | LanguageId::PostgreSql
            | LanguageId::MySql
            | LanguageId::Sqlite
            | LanguageId::TSql
            | LanguageId::DbMigration
    )
}

pub(crate) fn has_bridge_edge(matched_edges: &[&DepEdge]) -> bool {
    matched_edges.iter().any(|e| {
        matches!(
            e.kind,
            DepKind::TemplateRender | DepKind::RouteRef | DepKind::SchemaQuery | DepKind::SchemaRef
        ) || e.bridge_tool.is_some()
    })
}

pub(crate) fn augment_bridge_caller_info(
    file: &FileDepInput,
    src_opt: Option<&str>,
    matched_edges: &[&DepEdge],
    target_leaf: Option<&str>,
    imported: &mut Vec<String>,
    call_lines: &mut Vec<usize>,
) -> bool {
    let mut matched_target_sym = false;
    for edge in matched_edges {
        for sym in &edge.imported_symbols {
            push_unique_sym(imported, sym);
        }
        if let Some(leaf) = target_leaf {
            let clean_leaf = leaf.trim_start_matches('$');
            let edge_hits_leaf = edge.target.eq_ignore_ascii_case(clean_leaf)
                || edge
                    .target
                    .rsplit(['.', ':', '/', '\\'])
                    .next()
                    .is_some_and(|t| t.eq_ignore_ascii_case(clean_leaf))
                || edge
                    .imported_symbols
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(clean_leaf) || s.split('.').next().is_some_and(|p| p.eq_ignore_ascii_case(clean_leaf)))
                || edge.kind == DepKind::TemplateRender;
            if edge_hits_leaf {
                matched_target_sym = true;
            }
        }
        if let Some(src) = src_opt {
            find_bridge_lines_in_src(src, file.lang, edge, target_leaf, call_lines);
        }
        if call_lines.is_empty() {
            if let Some(ln) = parse_edge_line(&edge.source) {
                push_unique_line(call_lines, ln);
            } else if let Some(sym) = file
                .symbols
                .iter()
                .find(|s| s.qualified_name == edge.source || s.name == edge.source)
            {
                push_unique_line(call_lines, sym.start_line);
            }
        }
    }
    call_lines.sort_unstable();
    matched_target_sym
}

fn find_bridge_lines_in_src(
    src: &str,
    lang: LanguageId,
    edge: &DepEdge,
    target_leaf: Option<&str>,
    out: &mut Vec<usize>,
) {
    let stripped_tpl = edge.target.strip_prefix("templates/").unwrap_or(&edge.target);
    let target_low = edge.target.to_ascii_lowercase();
    let leaf_low = target_leaf.map(|l| l.trim_start_matches('$').to_ascii_lowercase());
    let mut in_twig_comment = false;

    for (idx, line) in src.lines().enumerate() {
        let mut work = line;
        if lang == LanguageId::Twig {
            if in_twig_comment {
                if let Some(end) = work.find("#}") {
                    in_twig_comment = false;
                    work = &work[end + 2..];
                } else {
                    continue;
                }
            }
            if let Some(start) = work.find("{#") {
                if !work[start + 2..].contains("#}") {
                    in_twig_comment = true;
                }
                work = &work[..start];
            }
        }
        let hit = match edge.kind {
            DepKind::TemplateRender => work.contains(stripped_tpl) || work.contains(&edge.target),
            DepKind::RouteRef => {
                let norm = work.replace("\\\\", "\\");
                norm.contains(&edge.target)
                    || edge.imported_symbols.iter().any(|s| contains_word(&norm, s))
            }
            DepKind::SchemaQuery | DepKind::SchemaRef => {
                let wl = work.to_ascii_lowercase();
                contains_word(&wl, &target_low)
                    || leaf_low.as_deref().is_some_and(|l| contains_word(&wl, l))
            }
            _ if is_bridge_or_markup_lang(lang) => {
                work.contains(&edge.target)
                    || work.contains(stripped_tpl)
                    || leaf_low
                        .as_deref()
                        .is_some_and(|l| contains_word(&work.to_ascii_lowercase(), l))
            }
            _ => false,
        };
        if hit {
            push_unique_line(out, idx + 1);
        }
    }
}

pub(crate) fn find_twig_consumer_hit(
    target_idx: usize,
    target_file: &FileDepInput,
    cand_file: &FileDepInput,
    cand_norm: &str,
    target_leaf: Option<&str>,
    ws: &WorkspaceIndex,
    project_root: &Path,
) -> Option<CallerHit> {
    if cand_file.lang != LanguageId::Twig {
        return None;
    }
    let clean_leaf = target_leaf.map(|s| s.trim_start_matches('$'));
    let mut passed_vars: Vec<String> = Vec::new();
    let mut scope_matched = false;

    for edge in &target_file.edges {
        if edge.kind != DepKind::TemplateRender {
            continue;
        }
        let resolves_to_cand = resolve_dep_edges(target_idx, target_file, edge, ws, project_root)
            .into_iter()
            .any(|o| matches!(o, ResolveOutcome::WorkspaceFile(p) if p == cand_norm));
        if !resolves_to_cand {
            continue;
        }
        if let Some(leaf) = clean_leaf {
            let scope_leaf = edge.source.rsplit([':', '.']).next().unwrap_or(&edge.source);
            if scope_leaf == leaf || edge.source == leaf {
                scope_matched = true;
                for v in &edge.imported_symbols {
                    push_unique_sym(&mut passed_vars, v);
                }
            } else if edge.imported_symbols.iter().any(|v| v == leaf) {
                push_unique_sym(&mut passed_vars, leaf);
            }
        } else {
            scope_matched = true;
            for v in &edge.imported_symbols {
                push_unique_sym(&mut passed_vars, v);
            }
        }
    }
    if passed_vars.is_empty() && !scope_matched {
        return None;
    }

    let mut matched_vars = Vec::new();
    let mut call_lines = Vec::new();
    for t_edge in &cand_file.edges {
        if t_edge.kind != DepKind::TemplateVar {
            continue;
        }
        if passed_vars.iter().any(|v| v == &t_edge.target) {
            push_unique_sym(&mut matched_vars, &t_edge.target);
            if let Some(ln) = parse_edge_line(&t_edge.source) {
                push_unique_line(&mut call_lines, ln);
            }
        }
    }
    if matched_vars.is_empty() {
        return None;
    }
    call_lines.sort_unstable();
    Some(CallerHit {
        caller_path: cand_file.path.clone(),
        imported_symbols: matched_vars,
        call_lines,
        bridge_tool: Some("symfony-twig"),
    })
}

fn push_unique_line(lines: &mut Vec<usize>, ln: usize) {
    if ln > 0 && !lines.contains(&ln) {
        lines.push(ln);
    }
}
