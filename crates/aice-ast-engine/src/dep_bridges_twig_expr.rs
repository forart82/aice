//! Twig variable, route, and controller bridge extraction.

use std::collections::HashSet;

use aice_lang_registry::{DepEdge, DepKind, RdNode};

const TWIG_KEYWORDS: &[&str] = &[
    "true", "false", "null", "none", "and", "or", "not", "in", "is", "if", "else", "elseif",
    "defined", "empty", "even", "odd", "same", "as", "b", "divisible", "by", "starts", "ends",
    "with", "matches", "loop", "app", "this", "self", "_self", "_context", "_charset", "only",
    "ignore", "missing", "sandboxed", "from", "import", "include", "extends", "block", "parent",
    "constant", "attribute", "range", "cycle", "random", "date", "max", "min", "source", "dump",
    "path", "url", "asset", "controller", "render", "csrf_token", "is_granted", "form",
    "form_start", "form_end", "form_widget", "form_row", "form_errors", "trans",
];

pub(crate) fn collect_twig_expr_bridges(root: &RdNode, deps: &mut Vec<DepEdge>) {
    enum Step<'a> {
        Node(&'a RdNode),
        PopScope,
    }
    let mut locals: Vec<HashSet<String>> = vec![HashSet::new()];
    let mut seen: HashSet<(usize, String, DepKind)> = HashSet::new();
    let mut stack = vec![Step::Node(root)];

    while let Some(step) = stack.pop() {
        let Step::Node(node) = step else {
            locals.pop();
            continue;
        };
        let mut pushed_scope = false;
        match node.kind.as_str() {
            "twig_output" | "twig_if" | "twig_elseif" => {
                if let Some(expr) = node.label.as_deref() {
                    scan_twig_expr(expr, node.start_line, &locals, &mut seen, deps);
                }
            }
            "twig_for" => {
                let mut new_locals = HashSet::new();
                if let Some(hdr) = node.label.as_deref() {
                    if let Some((lhs, rhs)) = split_for_in(hdr) {
                        scan_twig_expr(rhs, node.start_line, &locals, &mut seen, deps);
                        for v in lhs.split(',').map(str::trim).filter(|v| is_ident(v)) {
                            new_locals.insert(v.to_string());
                        }
                    } else {
                        scan_twig_expr(hdr, node.start_line, &locals, &mut seen, deps);
                    }
                }
                locals.push(new_locals);
                pushed_scope = true;
            }
            "twig_tag" => {
                if let Some(lbl) = node.label.as_deref()
                    && let Some(rest) = lbl.strip_prefix("set ")
                    && let Some((lhs, rhs)) = rest.split_once('=')
                {
                    scan_twig_expr(rhs, node.start_line, &locals, &mut seen, deps);
                    if let Some(top) = locals.last_mut() {
                        for v in lhs.split(',').map(str::trim).filter(|v| is_ident(v)) {
                            top.insert(v.to_string());
                        }
                    }
                }
            }
            "twig_block" | "twig_macro" | "twig_with" => {
                locals.push(HashSet::new());
                pushed_scope = true;
            }
            _ => {}
        }
        if pushed_scope {
            stack.push(Step::PopScope);
        }
        for child in node.children.iter().rev() {
            stack.push(Step::Node(child));
        }
    }
}

fn scan_twig_expr(
    expr: &str,
    line: usize,
    locals: &[HashSet<String>],
    seen: &mut HashSet<(usize, String, DepKind)>,
    deps: &mut Vec<DepEdge>,
) {
    let b = expr.as_bytes();
    let mut i = 0usize;
    let mut prev_sig: Option<u8> = None;
    let src_tag = format!("template:L{line}");

    while i < b.len() {
        let ch = b[i];
        if ch == b'\'' || ch == b'"' {
            i = skip_twig_string(b, i);
            prev_sig = Some(ch);
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == b'_' {
            let start = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let ident = &expr[start..i];
            let mut k = i;
            while k < b.len() && b[k].is_ascii_whitespace() {
                k += 1;
            }
            let next_ch = b.get(k).copied();
            if next_ch == Some(b'(') {
                handle_symfony_twig_call(ident, &expr[k + 1..], line, &src_tag, seen, deps);
                prev_sig = Some(b'a');
                continue;
            }
            let is_prop_or_filter = matches!(prev_sig, Some(b'.' | b'|'));
            let is_map_key = next_ch == Some(b':') && matches!(prev_sig, Some(b'{' | b','));
            let is_kw = TWIG_KEYWORDS.iter().any(|kw| kw.eq_ignore_ascii_case(ident));
            let is_local = locals.iter().any(|s| s.contains(ident));
            if !is_prop_or_filter
                && !is_map_key
                && !is_kw
                && !is_local
                && seen.insert((line, ident.to_string(), DepKind::TemplateVar))
            {
                deps.push(DepEdge::bridge(
                    src_tag.clone(),
                    ident,
                    DepKind::TemplateVar,
                    "twig-var",
                    vec![ident.to_string()],
                ));
            }
            prev_sig = Some(b'a');
            continue;
        }
        if !ch.is_ascii_whitespace() {
            prev_sig = Some(ch);
        }
        i += 1;
    }
}

fn handle_symfony_twig_call(
    func: &str,
    after_lparen: &str,
    line: usize,
    src_tag: &str,
    seen: &mut HashSet<(usize, String, DepKind)>,
    deps: &mut Vec<DepEdge>,
) {
    let Some(first_str) = parse_first_quoted_arg(after_lparen) else { return; };
    if matches!(func, "path" | "url") {
        if seen.insert((line, first_str.clone(), DepKind::RouteRef)) {
            deps.push(DepEdge::bridge(
                src_tag,
                first_str.clone(),
                DepKind::RouteRef,
                "symfony-route",
                vec![first_str],
            ));
        }
    } else if func == "controller" {
        let target = first_str.replace("\\\\", "\\");
        let leaf = target.rsplit([':', '\\']).next().unwrap_or(&target).to_string();
        if seen.insert((line, target.clone(), DepKind::RouteRef)) {
            deps.push(DepEdge::bridge(
                src_tag,
                target,
                DepKind::RouteRef,
                "symfony-controller",
                vec![leaf],
            ));
        }
    }
}

fn parse_first_quoted_arg(s: &str) -> Option<String> {
    let t = s.trim_start();
    let q = *t.as_bytes().first()?;
    if q != b'\'' && q != b'"' {
        return None;
    }
    let mut out = String::new();
    let mut chars = t[1..].chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(esc) = chars.next() {
                out.push(esc);
            }
        } else if ch as u8 == q {
            return (!out.is_empty()).then_some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn skip_twig_string(b: &[u8], start: usize) -> usize {
    let q = b[start];
    let mut i = start + 1;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 2;
            continue;
        }
        if b[i] == q {
            return i + 1;
        }
        i += 1;
    }
    b.len()
}

fn split_for_in(hdr: &str) -> Option<(&str, &str)> {
    let b = hdr.as_bytes();
    for i in 0..b.len().saturating_sub(3) {
        if b[i].is_ascii_whitespace()
            && b[i + 1..].get(..2).is_some_and(|p| p.eq_ignore_ascii_case(b"in"))
            && b.get(i + 3).is_some_and(u8::is_ascii_whitespace)
        {
            return Some((hdr[..i].trim(), hdr[i + 4..].trim()));
        }
    }
    None
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
