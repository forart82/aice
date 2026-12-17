//! Composer `composer.json` PSR-4 loader, Twig template resolver, and Symfony route resolver.

use std::path::Path;

use aice_lang_registry::{LanguageFamily, LanguageId};

use crate::dep_resolve::{WorkspaceIndex, probe_contained};
use crate::dep_resolve_lang::resolve_php;

pub(crate) fn load_composer_psr4(project_root: &Path) -> Vec<(String, Vec<String>)> {
    let Ok(raw) = std::fs::read_to_string(project_root.join("composer.json")) else {
        return Vec::new();
    };
    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    for section in ["autoload", "autoload-dev"] {
        if let Some(sec_obj) = find_json_object(&raw, section)
            && let Some(psr4_obj) = find_json_object(sec_obj, "psr-4")
        {
            parse_psr4_entries(psr4_obj, &mut entries);
        }
    }
    entries.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    entries
}

pub(crate) fn resolve_twig_template(
    from_dir: &str,
    spec: &str,
    idx: &WorkspaceIndex,
    root: &Path,
) -> Vec<String> {
    let clean = spec.trim().replace('\\', "/");
    if let Some(rest) = clean.strip_prefix('@')
        && let Some((bundle, sub)) = rest.split_once('/')
    {
        let b_no_suffix = bundle.strip_suffix("Bundle").unwrap_or(bundle);
        let candidates = [
            format!("templates/bundles/{b_no_suffix}Bundle/{sub}"),
            format!("templates/bundles/{bundle}/{sub}"),
            format!("src/{b_no_suffix}Bundle/Resources/views/{sub}"),
            format!("src/Bundle/{b_no_suffix}Bundle/Resources/views/{sub}"),
            format!("bundles/{b_no_suffix}/templates/{sub}"),
            format!("templates/{b_no_suffix}/{sub}"),
            format!("{bundle}/{sub}"),
        ];
        for cand in candidates {
            if let Some(p) = probe_contained("", &cand, idx, root) {
                return vec![p];
            }
        }
        return Vec::new();
    }
    let stripped = clean.strip_prefix("templates/").unwrap_or(&clean);
    for (base, rel) in [
        ("", clean.as_str()),
        (from_dir, clean.as_str()),
        ("templates", stripped),
        ("", stripped),
        (from_dir, stripped),
        ("views", stripped),
    ] {
        if let Some(p) = probe_contained(base, rel, idx, root) {
            return vec![p];
        }
    }
    Vec::new()
}

pub(crate) fn resolve_route_ref(
    from_idx: usize,
    from_dir: &str,
    spec: &str,
    tool: Option<&'static str>,
    idx: &WorkspaceIndex,
    root: &Path,
) -> Vec<String> {
    if tool == Some("symfony-route-def") {
        return Vec::new();
    }
    if tool == Some("symfony-controller") {
        let cls = spec.split("::").next().unwrap_or(spec).trim();
        return resolve_php(from_dir, cls, idx, root);
    }
    idx.route_definers
        .get(spec)
        .map(|list| {
            list.iter()
                .filter(|&&i| i != from_idx)
                .filter_map(|&i| idx.path_for_idx(i))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn resolve_schema_ref(
    from_idx: usize,
    from_dir: &str,
    spec: &str,
    idx: &WorkspaceIndex,
    root: &Path,
) -> Vec<String> {
    if spec.starts_with("http://") || spec.starts_with("https://") {
        return Vec::new();
    }
    if spec.contains('/') || spec.contains('.') {
        for base in [from_dir, ""] {
            if let Some(p) = probe_contained(base, spec, idx, root) {
                return vec![p];
            }
        }
    }
    let key = spec.to_ascii_lowercase();
    let short = key.rsplit('.').next().unwrap_or(&key);
    for lookup in [&key, short] {
        if let Some(list) = idx.schema_definers.get(lookup)
            && let Some(&ti) = list.iter().find(|&&i| i != from_idx)
            && let Some(path) = idx.path_for_idx(ti)
        {
            return vec![path];
        }
    }
    Vec::new()
}

pub(crate) fn resolve_schema_query(
    from_idx: usize,
    spec: &str,
    tool: Option<&'static str>,
    idx: &WorkspaceIndex,
) -> Vec<String> {
    let key = spec.to_ascii_lowercase();
    let short = key.rsplit('.').next().unwrap_or(&key);
    let mut hits = Vec::new();
    for lookup in [key.as_str(), short] {
        let Some(list) = idx.schema_definers.get(lookup) else { continue; };
        let preferred: Vec<usize> = list
            .iter()
            .copied()
            .filter(|&i| i != from_idx && matches_tool_lang(tool, idx.file_langs.get(i).copied()))
            .collect();
        let chosen = if !preferred.is_empty() {
            preferred
        } else {
            list.iter().copied().filter(|&i| i != from_idx).collect()
        };
        for ti in chosen {
            if let Some(p) = idx.path_for_idx(ti) && !hits.contains(&p) {
                hits.push(p);
            }
        }
        if !hits.is_empty() {
            return hits;
        }
    }
    hits
}

pub(crate) fn resolve_unique_schema_definer(
    from_idx: usize,
    spec: &str,
    idx: &WorkspaceIndex,
) -> Vec<String> {
    let key = spec.to_ascii_lowercase();
    if let Some(list) = idx.schema_definers.get(&key) {
        let mut distinct: Vec<usize> = list.iter().copied().filter(|&i| i != from_idx).collect();
        distinct.sort_unstable();
        distinct.dedup();
        if distinct.len() == 1 && let Some(path) = idx.path_for_idx(distinct[0]) {
            return vec![path];
        }
    }
    Vec::new()
}

fn matches_tool_lang(tool: Option<&'static str>, lang: Option<LanguageId>) -> bool {
    let Some(l) = lang else { return false; };
    match tool {
        Some("prisma-client") => l == LanguageId::Prisma,
        Some("graphql") => l == LanguageId::GraphQl,
        Some("sql-query") => {
            matches!(l.family(), LanguageFamily::Database) || l == LanguageId::Prisma
        }
        _ => true,
    }
}

fn find_json_object<'a>(src: &'a str, key: &str) -> Option<&'a str> {
    let b = src.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'"' {
            let (s, next_i) = parse_json_str(src, i)?;
            i = next_i;
            while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
            if s == key && b.get(i) == Some(&b':') {
                i += 1;
                while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
                if b.get(i) == Some(&b'{') {
                    let end = find_matching_brace(b, i)?;
                    return Some(&src[i + 1..end]);
                }
            }
            continue;
        }
        i += 1;
    }
    None
}

fn parse_psr4_entries(obj: &str, out: &mut Vec<(String, Vec<String>)>) {
    let b = obj.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b',') { i += 1; }
        if i >= b.len() || b[i] != b'"' { break; }
        let Some((ns_raw, mut j)) = parse_json_str(obj, i) else { break; };
        while j < b.len() && b[j].is_ascii_whitespace() { j += 1; }
        if b.get(j) != Some(&b':') { break; }
        j += 1;
        while j < b.len() && b[j].is_ascii_whitespace() { j += 1; }
        let mut dirs = Vec::new();
        if b.get(j) == Some(&b'"') {
            if let Some((d, nj)) = parse_json_str(obj, j) { dirs.push(d); j = nj; }
        } else if b.get(j) == Some(&b'[') {
            j += 1;
            while j < b.len() && b[j] != b']' {
                while j < b.len() && (b[j].is_ascii_whitespace() || b[j] == b',') { j += 1; }
                if b.get(j) == Some(&b'"') {
                    if let Some((d, nj)) = parse_json_str(obj, j) { dirs.push(d); j = nj; } else { break; }
                } else { break; }
            }
            if b.get(j) == Some(&b']') { j += 1; }
        }
        let mut ns = ns_raw.trim_start_matches('\\').replace('\\', "/");
        if !ns.is_empty() && !ns.ends_with('/') {
            ns.push('/');
        }
        let clean_dirs: Vec<String> = dirs
            .into_iter()
            .map(|d| d.trim().trim_matches('/').replace('\\', "/"))
            .collect();
        if !ns.is_empty() && !clean_dirs.is_empty() {
            out.push((ns, clean_dirs));
        }
        i = j;
    }
}

fn parse_json_str(src: &str, start: usize) -> Option<(String, usize)> {
    let b = src.as_bytes();
    if b.get(start) != Some(&b'"') { return None; }
    let mut out = String::new();
    let mut i = start + 1;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            let esc = b[i + 1];
            out.push(match esc { b'n' => '\n', b't' => '\t', b'r' => '\r', c => c as char });
            i += 2;
        } else if b[i] == b'"' {
            return Some((out, i + 1));
        } else {
            let ch = src[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    None
}

fn find_matching_brace(b: &[u8], open: usize) -> Option<usize> {
    let (mut depth, mut i, mut in_str) = (0usize, open, false);
    while i < b.len() {
        if in_str {
            if b[i] == b'\\' && i + 1 < b.len() { i += 2; continue; }
            if b[i] == b'"' { in_str = false; }
        } else if b[i] == b'"' {
            in_str = true;
        } else if b[i] == b'{' {
            depth += 1;
        } else if b[i] == b'}' {
            depth -= 1;
            if depth == 0 { return Some(i); }
        }
        i += 1;
    }
    None
}
