//! Symfony PHP <-> Twig cross-language bridge extraction, composer PSR-4 loader, and Twig resolver.

use std::collections::HashSet;

use aice_lang_registry::{DepEdge, DepKind, SymbolNode};

use crate::r5::cst_helpers::{child_kind_text, node_text, visit_named_preorder};

pub(crate) fn collect_php_twig_bridges(
    root: tree_sitter::Node<'_>,
    src: &str,
    syms: &[SymbolNode],
    deps: &mut Vec<DepEdge>,
) {
    let mut seen: HashSet<(String, String, DepKind)> = deps
        .iter()
        .map(|d| (d.source.clone(), d.target.clone(), d.kind))
        .collect();

    visit_named_preorder(root, |node| {
        if node.kind() == "member_call_expression" {
            handle_php_render_call(node, src, syms, deps, &mut seen);
        } else if node.kind() == "attribute" {
            handle_php_attribute(node, src, syms, deps, &mut seen);
        }
    });
}

fn handle_php_render_call(
    node: tree_sitter::Node<'_>,
    src: &str,
    syms: &[SymbolNode],
    deps: &mut Vec<DepEdge>,
    seen: &mut HashSet<(String, String, DepKind)>,
) {
    let Some(name_n) = node.child_by_field_name("name") else { return; };
    let method = node_text(name_n, src).trim();
    if !matches!(method, "render" | "renderView" | "renderBlock") {
        return;
    }
    let Some(args_node) = node.child_by_field_name("arguments") else { return; };
    let args = collect_php_args(args_node);
    let Some((tpl_arg_idx, tpl_raw)) = find_template_arg(&args, src, method) else { return; };
    let target = normalize_twig_target(&tpl_raw);
    let mut ctx_keys = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if i != tpl_arg_idx {
            extract_php_ctx_keys(*arg, src, &mut ctx_keys);
        }
    }
    let scope = enclosing_scope(node.start_byte(), syms, "php");
    push_bridge_dedup(deps, seen, scope, target, DepKind::TemplateRender, "symfony-twig", ctx_keys);
}

fn handle_php_attribute(
    node: tree_sitter::Node<'_>,
    src: &str,
    syms: &[SymbolNode],
    deps: &mut Vec<DepEdge>,
    seen: &mut HashSet<(String, String, DepKind)>,
) {
    let Some(attr_name) = extract_attr_leaf_name(node, src) else { return; };
    let Some(args_node) = find_child_kind(node, "arguments") else { return; };
    let args = collect_php_args(args_node);
    let scope = enclosing_scope(node.start_byte(), syms, "php");

    if attr_name.eq_ignore_ascii_case("Template") {
        let tpl = find_named_or_pos_str(&args, "template", 0, src);
        if let Some(raw) = tpl {
            let mut ctx_keys = Vec::new();
            if let Some(mnode) = ancestor_of_kind(node, "method_declaration") {
                extract_method_return_keys(mnode, src, &mut ctx_keys);
            }
            push_bridge_dedup(
                deps,
                seen,
                scope,
                normalize_twig_target(&raw),
                DepKind::TemplateRender,
                "symfony-twig",
                ctx_keys,
            );
        }
    } else if attr_name.eq_ignore_ascii_case("Route")
        && let Some(route_name) = find_named_str(&args, "name", src)
    {
        push_bridge_dedup(
            deps,
            seen,
            scope,
            route_name.clone(),
            DepKind::RouteRef,
            "symfony-route-def",
            vec![route_name],
        );
    }
}

fn push_bridge_dedup(
    deps: &mut Vec<DepEdge>,
    seen: &mut HashSet<(String, String, DepKind)>,
    source: &str,
    target: String,
    kind: DepKind,
    bridge_tool: &'static str,
    keys: Vec<String>,
) {
    let key = (source.to_string(), target.clone(), kind);
    if seen.insert(key) {
        deps.push(DepEdge::bridge(source, target, kind, bridge_tool, keys));
    } else if let Some(existing) = deps
        .iter_mut()
        .find(|d| d.source == source && d.target == target && d.kind == kind)
    {
        for k in keys {
            if !existing.imported_symbols.contains(&k) {
                existing.imported_symbols.push(k);
            }
        }
    }
}

fn collect_php_args<'a>(args_node: tree_sitter::Node<'a>) -> Vec<tree_sitter::Node<'a>> {
    (0..args_node.named_child_count())
        .filter_map(|i| args_node.named_child(i as u32))
        .filter(|c| c.kind() == "argument")
        .collect()
}

fn arg_name_and_val<'a>(
    arg: tree_sitter::Node<'a>,
    src: &'a str,
) -> (Option<&'a str>, Option<tree_sitter::Node<'a>>) {
    let name = arg.child_by_field_name("name").map(|n| node_text(n, src).trim());
    let val = (0..arg.named_child_count())
        .filter_map(|i| arg.named_child(i as u32))
        .find(|c| arg.child_by_field_name("name") != Some(*c));
    (name, val)
}

fn find_template_arg(
    args: &[tree_sitter::Node<'_>],
    src: &str,
    method: &str,
) -> Option<(usize, String)> {
    for (i, &arg) in args.iter().enumerate() {
        let (name, val) = arg_name_and_val(arg, src);
        let is_named_tpl = name.is_some_and(|n| matches!(n, "view" | "template" | "name"));
        if (is_named_tpl || i == 0)
            && let Some(v) = val
            && let Some(s) = extract_php_str_lit(v, src)
        {
            if method == "renderBlock" && !looks_like_template_path(&s) {
                return None;
            }
            return Some((i, s));
        }
    }
    None
}

fn find_named_str(args: &[tree_sitter::Node<'_>], key: &str, src: &str) -> Option<String> {
    for &arg in args {
        let (name, val) = arg_name_and_val(arg, src);
        if name == Some(key) && let Some(v) = val {
            return extract_php_str_lit(v, src);
        }
    }
    None
}

fn find_named_or_pos_str(
    args: &[tree_sitter::Node<'_>],
    key: &str,
    pos: usize,
    src: &str,
) -> Option<String> {
    find_named_str(args, key, src).or_else(|| {
        let (_, val) = arg_name_and_val(*args.get(pos)?, src);
        extract_php_str_lit(val?, src)
    })
}

fn extract_php_ctx_keys(arg: tree_sitter::Node<'_>, src: &str, out: &mut Vec<String>) {
    let (_, Some(val)) = arg_name_and_val(arg, src) else { return; };
    extract_php_array_or_compact_keys(val, src, out);
}

fn extract_php_array_or_compact_keys(node: tree_sitter::Node<'_>, src: &str, out: &mut Vec<String>) {
    match node.kind() {
        "array_creation_expression" => {
            for i in 0..node.named_child_count() {
                let Some(el) = node.named_child(i as u32) else { continue; };
                if el.kind() == "array_element_initializer"
                    && el.named_child_count() >= 2
                    && let Some(k) = el.named_child(0).and_then(|n| extract_php_str_lit(n, src))
                    && !out.contains(&k)
                {
                    out.push(k);
                }
            }
        }
        "function_call_expression" => {
            let is_compact = node
                .child_by_field_name("function")
                .is_some_and(|f| node_text(f, src).trim().eq_ignore_ascii_case("compact"));
            if is_compact && let Some(a) = node.child_by_field_name("arguments") {
                for arg in collect_php_args(a) {
                    if let (_, Some(v)) = arg_name_and_val(arg, src)
                        && let Some(k) = extract_php_str_lit(v, src)
                        && !out.contains(&k)
                    {
                        out.push(k);
                    }
                }
            }
        }
        _ => {}
    }
}

fn extract_method_return_keys(method: tree_sitter::Node<'_>, src: &str, out: &mut Vec<String>) {
    visit_named_preorder(method, |n| {
        if n.kind() == "return_statement"
            && let Some(expr) = n.named_child(0)
        {
            extract_php_array_or_compact_keys(expr, src, out);
        }
    });
}

fn extract_php_str_lit(node: tree_sitter::Node<'_>, src: &str) -> Option<String> {
    if !matches!(node.kind(), "string" | "encapsed_string") {
        return None;
    }
    let s = child_kind_text(node, "string_content", src)
        .unwrap_or_else(|| node_text(node, src).trim_matches(['"', '\'']))
        .trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn extract_attr_leaf_name<'a>(attr: tree_sitter::Node<'a>, src: &'a str) -> Option<&'a str> {
    let first = attr.named_child(0)?;
    let raw = node_text(first, src).trim();
    raw.rsplit('\\').next().filter(|s| !s.is_empty())
}

fn find_child_kind<'a>(node: tree_sitter::Node<'a>, kind: &str) -> Option<tree_sitter::Node<'a>> {
    (0..node.named_child_count())
        .filter_map(|i| node.named_child(i as u32))
        .find(|c| c.kind() == kind)
}

fn ancestor_of_kind<'a>(node: tree_sitter::Node<'a>, kind: &str) -> Option<tree_sitter::Node<'a>> {
    let mut cur = node.parent();
    while let Some(p) = cur {
        if p.kind() == kind {
            return Some(p);
        }
        cur = p.parent();
    }
    None
}

pub(crate) fn enclosing_scope<'a>(byte: usize, syms: &'a [SymbolNode], default: &'a str) -> &'a str {
    syms.iter()
        .filter(|s| s.start_byte <= byte && byte <= s.end_byte && s.end_byte > s.start_byte)
        .min_by_key(|s| s.end_byte - s.start_byte)
        .map_or(default, |s| s.qualified_name.as_str())
}

fn looks_like_template_path(s: &str) -> bool {
    s.ends_with(".twig") || s.contains(".html") || s.contains('/') || s.starts_with('@')
}

fn normalize_twig_target(raw: &str) -> String {
    let clean = raw.trim().replace('\\', "/");
    if clean.starts_with('@') || clean.starts_with("templates/") {
        clean
    } else {
        format!("templates/{}", clean.trim_start_matches('/'))
    }
}
