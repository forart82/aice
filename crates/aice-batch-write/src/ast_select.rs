use std::path::Path;

use aice_lang_registry::SymbolNode;

pub enum ParsedSel {
    Symbol { name: String, ordinal: Option<usize> },
    IntraBlock { symbol: String, pattern: String },
}

pub fn parse_ast_selector(raw: &str) -> ParsedSel {
    let t = raw.trim();
    if let Some((sym, pat)) = t.split_once('@')
        && !sym.is_empty()
        && !pat.is_empty()
    {
        if pat == "first" {
            return ParsedSel::Symbol { name: sym.to_string(), ordinal: Some(1) };
        }
        if pat.bytes().all(|b| b.is_ascii_digit()) {
            return ParsedSel::Symbol { name: sym.to_string(), ordinal: pat.parse().ok() };
        }
        return ParsedSel::IntraBlock { symbol: sym.to_string(), pattern: pat.to_string() };
    }
    ParsedSel::Symbol { name: t.to_string(), ordinal: None }
}

fn norm_qname(s: &str) -> String {
    s.replace("::", ".")
}

pub fn resolve_symbol_node<'a>(
    syms: &'a [SymbolNode],
    name: &str,
    ordinal: Option<usize>,
) -> Result<&'a SymbolNode, String> {
    resolve_symbol_node_in_file(syms, name, ordinal, None, None)
}

pub fn resolve_symbol_node_in_file<'a>(
    syms: &'a [SymbolNode],
    name: &str,
    ordinal: Option<usize>,
    display_path: Option<&Path>,
    src: Option<&str>,
) -> Result<&'a SymbolNode, String> {
    let target = name.trim();
    let twig = target
        .strip_prefix("block ")
        .map(|r| format!("block:{}", r.trim()))
        .or_else(|| target.strip_prefix("macro ").map(|r| format!("macro:{}", r.trim())));
    let norm = norm_qname(target);
    let mut hits: Vec<&SymbolNode> = syms
        .iter()
        .filter(|s| {
            s.qualified_name == target
                || norm_qname(&s.qualified_name) == norm
                || twig.as_deref() == Some(s.qualified_name.as_str())
        })
        .collect();
    if hits.is_empty() && norm.contains('.') {
        let suffix = format!(".{norm}");
        hits = syms
            .iter()
            .filter(|s| norm_qname(&s.qualified_name).ends_with(&suffix))
            .collect();
    }
    if hits.is_empty() && twig.is_none() {
        hits = syms.iter().filter(|s| s.name == target).collect();
    }
    let loc_suffix = display_path
        .map(|p| format!(" in {} (L1)", p.display()))
        .unwrap_or_default();
    if hits.is_empty() {
        let mut avail: Vec<String> = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for s in syms {
            if !seen.contains(&s.qualified_name.as_str()) {
                seen.push(&s.qualified_name);
                avail.push(format!("{} (L{})", s.qualified_name, s.start_line));
                if avail.len() >= 12 {
                    break;
                }
            }
        }
        let hint = if avail.is_empty() {
            " (use :imports, :eof, or <<<\\nold\\n===\\nnew\\n>>> hunk)".to_string()
        } else {
            let extra = if syms.len() > avail.len() { ", ..." } else { "" };
            format!(
                " (available: {}{extra}; or use :imports, :eof, or <<<\\nold\\n===\\nnew\\n>>> hunk)",
                avail.join(", ")
            )
        };
        let ctx = src
            .filter(|s| !s.is_empty())
            .map(|s| format!("\n{}", crate::diagnostics::format_context_window(s, 1, 1)))
            .unwrap_or_default();
        return Err(format!("Symbol '{target}' not found{loc_suffix}{hint}{ctx}"));
    }
    let ord = ordinal.unwrap_or(1);
    if ord == 0 || ord > hits.len() {
        let hit_lines = hits
            .iter()
            .map(|h| format!("L{}", h.start_line))
            .collect::<Vec<_>>()
            .join(", ");
        let in_file = display_path
            .map(|p| format!(" in {}", p.display()))
            .unwrap_or_default();
        let ctx = src
            .filter(|s| !s.is_empty())
            .and_then(|s| hits.first().map(|h| format!("\n{}", crate::diagnostics::format_context_window(s, h.start_line, h.start_line))))
            .unwrap_or_default();
        return Err(format!(
            "Symbol '{target}' ordinal {ord} out of range{in_file} (found {} at {hit_lines}){ctx}",
            hits.len()
        ));
    }
    Ok(hits[ord - 1])
}
