//! Pure token scanners for SQL table references, GraphQL refs, and Prisma `@@map` directives.

use std::collections::HashSet;

use aice_lang_registry::{DepEdge, DepKind};

const SQL_STOP_WORDS: &[&str] = &[
    "SELECT", "WHERE", "SET", "VALUES", "ON", "AS", "AND", "OR", "NOT", "IN", "IS", "NULL",
    "DUAL", "UNNEST", "LATERAL", "ONLY", "TABLE", "IF", "EXISTS", "INNER", "LEFT", "RIGHT",
    "FULL", "OUTER", "CROSS", "JOIN", "FROM", "INTO", "UPDATE", "DELETE", "INSERT", "WITH",
    "CASE", "WHEN", "THEN", "ELSE", "END", "GROUP", "ORDER", "BY", "HAVING", "LIMIT",
];

const GQL_SCALARS: &[&str] = &["ID", "String", "Int", "Float", "Boolean"];

pub(crate) fn extract_sql_tables(sql: &str) -> Vec<String> {
    let tokens = tokenize_sql_light(sql);
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        let up = tokens[i].to_ascii_uppercase();
        if matches!(up.as_str(), "FROM" | "JOIN" | "INTO" | "UPDATE") {
            let mut j = i + 1;
            if j < tokens.len() && tokens[j].eq_ignore_ascii_case("ONLY") {
                j += 1;
            }
            if let Some(tok) = tokens.get(j) {
                let clean = tok.trim_matches(['"', '`', '[', ']']);
                if !clean.is_empty()
                    && !clean.starts_with(['(', '$', '?', ':', '@', '\''])
                    && clean.as_bytes()[0].is_ascii_alphabetic()
                    && !SQL_STOP_WORDS.iter().any(|w| w.eq_ignore_ascii_case(clean))
                {
                    let mut full = clean.to_string();
                    if tokens.get(j + 1).is_some_and(|t| t == ".")
                        && let Some(sub) = tokens.get(j + 2)
                    {
                        let sub_c = sub.trim_matches(['"', '`', '[', ']']);
                        if !sub_c.is_empty() && sub_c.as_bytes()[0].is_ascii_alphabetic() {
                            full = format!("{full}.{sub_c}");
                        }
                    }
                    if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&full)) {
                        out.push(full);
                    }
                }
            }
        }
        i += 1;
    }
    out
}

fn tokenize_sql_light(sql: &str) -> Vec<String> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if b[i].is_ascii_whitespace() || b[i] == b',' || b[i] == b';' {
            i += 1;
            continue;
        }
        if b[i] == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' { i += 1; }
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') { i += 1; }
            i = (i + 2).min(b.len());
            continue;
        }
        if b[i] == b'\'' {
            i += 1;
            while i < b.len() {
                if b[i] == b'\'' {
                    if b.get(i + 1) == Some(&b'\'') { i += 2; continue; }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if matches!(b[i], b'"' | b'`' | b'[') {
            let close = if b[i] == b'[' { b']' } else { b[i] };
            let s = i;
            i += 1;
            while i < b.len() && b[i] != close { i += 1; }
            i = (i + 1).min(b.len());
            out.push(sql[s..i].to_string());
            continue;
        }
        if b[i] == b'.' || b[i] == b'(' || b[i] == b')' {
            out.push((b[i] as char).to_string());
            i += 1;
            continue;
        }
        if b[i] == b'$' && b.get(i + 1) == Some(&b'{') {
            i += 2;
            let mut d = 1usize;
            while i < b.len() && d > 0 {
                if b[i] == b'{' { d += 1; } else if b[i] == b'}' { d -= 1; }
                i += 1;
            }
            out.push("$expr".to_string());
            continue;
        }
        let s = i;
        while i < b.len()
            && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'$' | b'?' | b':'))
        {
            i += 1;
        }
        if i > s {
            out.push(sql[s..i].to_string());
        } else {
            i += 1;
        }
    }
    out
}

pub(crate) fn extract_gql_refs(gql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let b = gql.as_bytes();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut prev_tok = String::new();
    let mut expect_type = false;

    while i < b.len() {
        let ch = b[i];
        if ch.is_ascii_whitespace() || ch == b',' {
            i += 1;
            continue;
        }
        if ch == b'#' {
            while i < b.len() && b[i] != b'\n' { i += 1; }
            continue;
        }
        if ch == b'"' {
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' && i + 1 < b.len() { i += 2; continue; }
                if b[i] == b'"' { i += 1; break; }
                i += 1;
            }
            prev_tok.clear();
            continue;
        }
        if b[i..].starts_with(b"...") {
            i += 3;
            prev_tok = "...".to_string();
            continue;
        }
        if ch == b'{' { brace_depth += 1; expect_type = false; prev_tok = "{".into(); i += 1; continue; }
        if ch == b'}' { brace_depth = brace_depth.saturating_sub(1); prev_tok = "}".into(); i += 1; continue; }
        if ch == b'(' { paren_depth += 1; prev_tok = "(".into(); i += 1; continue; }
        if ch == b')' { paren_depth = paren_depth.saturating_sub(1); expect_type = false; prev_tok = ")".into(); i += 1; continue; }
        if ch == b':' {
            if paren_depth > 0 && prev_tok.starts_with('$') {
                expect_type = true;
            }
            prev_tok = ":".into();
            i += 1;
            continue;
        }
        if ch == b'$' || ch.is_ascii_alphabetic() || ch == b'_' {
            let s = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') { i += 1; }
            let tok = &gql[s..i];
            if expect_type && !tok.starts_with('$') {
                if !GQL_SCALARS.contains(&tok) {
                    push_unique(&mut out, tok);
                }
                expect_type = false;
            } else if (prev_tok == "..." && tok != "on")
                || (prev_tok == "on" && !GQL_SCALARS.contains(&tok))
                || (matches!(prev_tok.as_str(), "query" | "mutation" | "subscription" | "fragment")
                    && !tok.starts_with('$'))
            {
                push_unique(&mut out, tok);
            } else if brace_depth == 1
                && paren_depth == 0
                && !tok.starts_with('$')
                && !tok.starts_with("__")
                && !matches!(tok, "query" | "mutation" | "subscription" | "fragment" | "on")
            {
                let mut k = i;
                while k < b.len() && b[k].is_ascii_whitespace() { k += 1; }
                if b.get(k) != Some(&b':') {
                    push_unique(&mut out, tok);
                }
            }
            prev_tok = tok.to_string();
            continue;
        }
        if !matches!(ch, b'[' | b']' | b'!') {
            prev_tok.clear();
        }
        i += 1;
    }
    out
}

pub(crate) fn collect_prisma_map_deps(src: &str, deps: &mut Vec<DepEdge>) {
    let mut cur_model: Option<String> = None;
    let mut brace_depth = 0usize;
    let mut seen: HashSet<(String, String)> = HashSet::new();

    for raw_line in src.lines() {
        let line = raw_line.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if brace_depth == 0
            && let Some(rest) = line
                .strip_prefix("model ")
                .or_else(|| line.strip_prefix("view "))
            && let Some(name) = rest.split_whitespace().next()
        {
            cur_model = Some(name.trim_end_matches('{').to_string());
        }
        if let Some(ref model) = cur_model
            && let Some(pos) = line.find("@@map(")
        {
            let after = &line[pos + 6..];
            if let Some(q1) = after.find('"')
                && let Some(q2) = after[q1 + 1..].find('"')
            {
                let tbl = &after[q1 + 1..q1 + 1 + q2];
                if !tbl.is_empty() && seen.insert((model.clone(), tbl.to_string())) {
                    deps.push(DepEdge::bridge(
                        model.clone(),
                        tbl,
                        DepKind::SchemaRef,
                        "prisma-map",
                        vec![model.clone()],
                    ));
                }
            }
        }
        for ch in line.bytes() {
            if ch == b'{' { brace_depth += 1; }
            else if ch == b'}' {
                brace_depth = brace_depth.saturating_sub(1);
                if brace_depth == 0 {
                    cur_model = None;
                }
            }
        }
    }
}

fn push_unique(out: &mut Vec<String>, val: &str) {
    if !val.is_empty() && !out.iter().any(|x| x == val) {
        out.push(val.to_string());
    }
}
