//! Cross-language data bridges: Prisma client, inline SQL queries, GraphQL queries, and schema resolution.

use std::collections::HashSet;

use aice_lang_registry::{DepEdge, DepKind, SymbolNode};

use crate::dep_bridges_data_scan::{extract_gql_refs, extract_sql_tables};
use crate::dep_bridges_php_twig::enclosing_scope;
use crate::r5::cst_helpers::{node_text, visit_named_preorder};

const PRISMA_OPS: &[&str] = &[
    "findMany", "findUnique", "findUniqueOrThrow", "findFirst", "findFirstOrThrow", "create",
    "createMany", "createManyAndReturn", "update", "updateMany", "upsert", "delete", "deleteMany",
    "count", "aggregate", "groupBy",
];

const SQL_CALL_METHODS: &[&str] = &[
    "query", "execute", "prepare", "raw", "$queryRawUnsafe", "$executeRawUnsafe", "queryRaw",
    "executeRaw", "executeQuery", "fetchAllAssociative", "fetchAssociative", "fetchOne",
    "query_as", "query_scalar", "exec", "Query", "QueryRow", "Exec",
];

pub(crate) fn collect_data_bridge_deps(
    root: tree_sitter::Node<'_>,
    src: &str,
    syms: &[SymbolNode],
    default_scope: &str,
    deps: &mut Vec<DepEdge>,
) {
    let mut seen: HashSet<(String, String, DepKind)> = deps
        .iter()
        .map(|d| (d.source.clone(), d.target.clone(), d.kind))
        .collect();

    visit_named_preorder(root, |node| {
        let kind = node.kind();
        if matches!(
            kind,
            "call_expression"
                | "member_call_expression"
                | "function_call_expression"
                | "method_invocation"
                | "macro_invocation"
                | "call"
                | "tagged_template_expression"
        ) {
            let scope = enclosing_scope(node.start_byte(), syms, default_scope);
            check_prisma_call(node, src, scope, deps, &mut seen);
            check_tagged_or_string_query(node, src, scope, deps, &mut seen);
        }
    });
}

fn check_prisma_call(
    node: tree_sitter::Node<'_>,
    src: &str,
    scope: &str,
    deps: &mut Vec<DepEdge>,
    seen: &mut HashSet<(String, String, DepKind)>,
) {
    let Some(callee_n) = node
        .child_by_field_name("function")
        .or_else(|| node.child_by_field_name("method"))
    else {
        return;
    };
    let raw: String = node_text(callee_n, src)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let norm = raw.replace("?.", ".").replace("->", ".");
    let segs: Vec<&str> = norm.split('.').filter(|s| !s.is_empty()).collect();
    if segs.len() < 3 {
        return;
    }
    let op = segs[segs.len() - 1];
    let model = segs[segs.len() - 2];
    let client = segs[segs.len() - 3];
    if !PRISMA_OPS.contains(&op) || model.starts_with('$') {
        return;
    }
    let client_low = client.trim_start_matches('$').to_ascii_lowercase();
    if !matches!(client_low.as_str(), "prisma" | "prismaclient" | "tx") {
        return;
    }
    push_schema_query(
        deps,
        seen,
        scope,
        model.to_string(),
        "prisma-client",
        vec![format!("{model}.{op}")],
    );
}

fn check_tagged_or_string_query(
    node: tree_sitter::Node<'_>,
    src: &str,
    scope: &str,
    deps: &mut Vec<DepEdge>,
    seen: &mut HashSet<(String, String, DepKind)>,
) {
    let tag_text = callee_leaf_name(node, src);
    let Some(leaf) = tag_text else { return; };

    // 1. Tagged templates (`sql\`...\``, `prisma.$queryRaw\`...\``, `gql\`...\``)
    if let Some(tpl) = find_direct_template(node) {
        let body = strip_template_quotes(node_text(tpl, src));
        if is_sql_tag(&leaf) {
            emit_sql_tables(body, scope, deps, seen);
            return;
        }
        if is_gql_tag(&leaf) {
            emit_gql_refs(body, scope, deps, seen);
            return;
        }
    }

    // 2. Method/function call with string/template arg
    let is_sql_fn = SQL_CALL_METHODS.contains(&leaf.as_str()) || is_sql_tag(&leaf);
    let is_gql_fn = is_gql_tag(&leaf);
    if !is_sql_fn && !is_gql_fn {
        return;
    }
    let Some(lit) = find_first_string_arg(node, src) else { return; };
    if is_gql_fn {
        emit_gql_refs(&lit, scope, deps, seen);
    } else if looks_like_sql(&lit) {
        emit_sql_tables(&lit, scope, deps, seen);
    }
}

fn callee_leaf_name(node: tree_sitter::Node<'_>, src: &str) -> Option<String> {
    let raw = node
        .child_by_field_name("function")
        .or_else(|| node.child_by_field_name("name"))
        .or_else(|| node.child_by_field_name("macro"))
        .or_else(|| node.child_by_field_name("method"))
        .or_else(|| (node.kind() == "tagged_template_expression").then(|| node.named_child(0)).flatten())
        .map(|n| node_text(n, src).trim())?;
    let cleaned = raw.split('<').next().unwrap_or(raw).trim();
    let leaf = cleaned
        .rsplit(['.', ':', '>'])
        .next()
        .unwrap_or(cleaned)
        .trim_end_matches('!')
        .trim();
    (!leaf.is_empty()).then(|| leaf.to_string())
}

fn find_direct_template<'a>(node: tree_sitter::Node<'a>) -> Option<tree_sitter::Node<'a>> {
    if let Some(args) = node.child_by_field_name("arguments")
        && args.kind() == "template_string"
    {
        return Some(args);
    }
    (0..node.named_child_count())
        .filter_map(|i| node.named_child(i as u32))
        .find(|c| c.kind() == "template_string")
}

fn find_first_string_arg(node: tree_sitter::Node<'_>, src: &str) -> Option<String> {
    let container = node
        .child_by_field_name("arguments")
        .or_else(|| {
            (0..node.named_child_count())
                .filter_map(|i| node.named_child(i as u32))
                .find(|c| matches!(c.kind(), "arguments" | "argument_list" | "token_tree"))
        })
        .unwrap_or(node);
    for i in 0..container.named_child_count() {
        let Some(mut ch) = container.named_child(i as u32) else { continue; };
        if ch.kind() == "argument"
            && let Some(inner) = ch.named_child(0)
        {
            ch = inner;
        }
        if matches!(
            ch.kind(),
            "string"
                | "template_string"
                | "string_literal"
                | "raw_string_literal"
                | "interpreted_string_literal"
                | "encapsed_string"
                | "heredoc"
        ) {
            let body = strip_template_quotes(node_text(ch, src));
            if !body.is_empty() {
                return Some(body.to_string());
            }
        }
    }
    None
}

fn strip_template_quotes(raw: &str) -> &str {
    let t = raw.trim();
    if let Some(s) = t.strip_prefix("r#\"").and_then(|x| x.strip_suffix("\"#")) {
        return s;
    }
    if let Some(s) = t.strip_prefix("r\"").and_then(|x| x.strip_suffix('"')) {
        return s;
    }
    t.trim_matches(['"', '\'', '`'])
}

fn is_sql_tag(leaf: &str) -> bool {
    leaf.eq_ignore_ascii_case("sql")
        || leaf.eq_ignore_ascii_case("$queryRaw")
        || leaf.eq_ignore_ascii_case("$executeRaw")
        || leaf.eq_ignore_ascii_case("rawSql")
}

fn is_gql_tag(leaf: &str) -> bool {
    leaf.eq_ignore_ascii_case("gql") || leaf.eq_ignore_ascii_case("graphql")
}

fn looks_like_sql(s: &str) -> bool {
    let up = s.to_ascii_uppercase();
    (up.contains("SELECT ") && up.contains("FROM "))
        || up.contains("INSERT INTO ")
        || (up.contains("UPDATE ") && up.contains("SET "))
        || up.contains("DELETE FROM ")
}

fn emit_sql_tables(
    sql: &str,
    scope: &str,
    deps: &mut Vec<DepEdge>,
    seen: &mut HashSet<(String, String, DepKind)>,
) {
    for tbl in extract_sql_tables(sql) {
        push_schema_query(deps, seen, scope, tbl.clone(), "sql-query", vec![tbl]);
    }
}

fn emit_gql_refs(
    gql: &str,
    scope: &str,
    deps: &mut Vec<DepEdge>,
    seen: &mut HashSet<(String, String, DepKind)>,
) {
    for r in extract_gql_refs(gql) {
        push_schema_query(deps, seen, scope, r.clone(), "graphql", vec![r]);
    }
}

fn push_schema_query(
    deps: &mut Vec<DepEdge>,
    seen: &mut HashSet<(String, String, DepKind)>,
    scope: &str,
    target: String,
    tool: &'static str,
    syms: Vec<String>,
) {
    if seen.insert((scope.to_string(), target.clone(), DepKind::SchemaQuery)) {
        deps.push(DepEdge::bridge(scope, target, DepKind::SchemaQuery, tool, syms));
    }
}
