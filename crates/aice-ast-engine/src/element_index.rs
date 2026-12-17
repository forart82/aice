//! Workspace sibling / duplicate / template-var / mirror-impl / test index (answers Q4 `also-in`).

use std::cmp::Reverse;
use std::collections::HashMap;

use aice_lang_registry::{DepKind, LanguageFamily, LanguageId, RelationKind, SiblingHit, SymbolKind};

use crate::dep_callers_bridge::parse_edge_line;
use crate::dep_graph::FileDepInput;

pub const DEFAULT_SIBLING_CAP: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiblingQueryResult {
    pub hits: Vec<SiblingHit>,
    pub overflow: usize,
}

#[derive(Debug, Clone)]
struct IndexedEntry {
    path: String,
    lang: LanguageId,
    line: usize,
    symbol: String,
    sym_kind: Option<SymbolKind>,
    dep_kind: Option<DepKind>,
    is_test: bool,
}

#[derive(Debug, Default)]
pub struct ElementIndex {
    by_norm: HashMap<String, Vec<IndexedEntry>>,
    extra: HashMap<String, Vec<SiblingHit>>,
}

pub fn normalize_element_name(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('$');
    let leaf = trimmed.rsplit([':', '.', '/']).next().unwrap_or(trimmed);
    let leaf = leaf.trim_start_matches('$');
    leaf.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

impl ElementIndex {
    pub fn build(workspace: &[FileDepInput]) -> Self {
        let mut by_norm: HashMap<String, Vec<IndexedEntry>> = HashMap::new();
        for file in workspace {
            let norm_path = clean_path(&file.path);
            let is_test = is_test_path(&norm_path);
            for sym in &file.symbols {
                let key = normalize_element_name(&sym.name);
                if key.len() < 2 {
                    continue;
                }
                by_norm.entry(key).or_default().push(IndexedEntry {
                    path: norm_path.clone(),
                    lang: file.lang,
                    line: sym.start_line.max(1),
                    symbol: sym.name.clone(),
                    sym_kind: Some(sym.kind),
                    dep_kind: None,
                    is_test,
                });
            }
            for edge in &file.edges {
                match edge.kind {
                    DepKind::TemplateVar => {
                        let key = normalize_element_name(&edge.target);
                        if key.len() < 2 {
                            continue;
                        }
                        let line = parse_edge_line(&edge.source).unwrap_or(1);
                        by_norm.entry(key).or_default().push(IndexedEntry {
                            path: norm_path.clone(),
                            lang: file.lang,
                            line,
                            symbol: edge.target.clone(),
                            sym_kind: None,
                            dep_kind: Some(DepKind::TemplateVar),
                            is_test,
                        });
                    }
                    DepKind::TemplateRender => {
                        let line = symbol_line_for_scope(file, &edge.source).unwrap_or(1);
                        for k in &edge.imported_symbols {
                            let key = normalize_element_name(k);
                            if key.len() < 2 {
                                continue;
                            }
                            by_norm.entry(key).or_default().push(IndexedEntry {
                                path: norm_path.clone(),
                                lang: file.lang,
                                line,
                                symbol: k.clone(),
                                sym_kind: None,
                                dep_kind: Some(DepKind::TemplateRender),
                                is_test,
                            });
                        }
                    }
                    DepKind::RouteRef | DepKind::SchemaQuery => {
                        let key = normalize_element_name(&edge.target);
                        if key.len() < 2 {
                            continue;
                        }
                        let line = parse_edge_line(&edge.source)
                            .or_else(|| symbol_line_for_scope(file, &edge.source))
                            .unwrap_or(1);
                        by_norm.entry(key).or_default().push(IndexedEntry {
                            path: norm_path.clone(),
                            lang: file.lang,
                            line,
                            symbol: edge.target.clone(),
                            sym_kind: None,
                            dep_kind: Some(edge.kind),
                            is_test,
                        });
                    }
                    _ => {}
                }
            }
        }
        Self { by_norm, extra: HashMap::new() }
    }

    pub fn register_extra(&mut self, name: &str, hit: SiblingHit) {
        let key = normalize_element_name(name);
        if !key.is_empty() {
            self.extra.entry(key).or_default().push(hit);
        }
    }

    pub fn query(
        &self,
        focal_path: &str,
        focal_lang: LanguageId,
        focal_sym_kind: Option<SymbolKind>,
        query_name: &str,
        cap: usize,
    ) -> SiblingQueryResult {
        let key = normalize_element_name(query_name);
        if key.is_empty() {
            return SiblingQueryResult { hits: Vec::new(), overflow: 0 };
        }
        let focal_norm = clean_path(focal_path);
        let raw_leaf = query_name
            .trim()
            .trim_start_matches('$')
            .rsplit([':', '.', '/'])
            .next()
            .unwrap_or(query_name)
            .trim_start_matches('$');

        let mut best_by_key: HashMap<(String, RelationKind), SiblingHit> = HashMap::new();
        if let Some(entries) = self.by_norm.get(&key) {
            for e in entries {
                if e.path == focal_norm {
                    continue;
                }
                let hit = classify_entry(e, focal_lang, focal_sym_kind, raw_leaf);
                insert_best(&mut best_by_key, hit);
            }
        }
        if let Some(extras) = self.extra.get(&key) {
            for ex in extras {
                let norm_ex = clean_path(&ex.path);
                if norm_ex == focal_norm {
                    continue;
                }
                let mut h = ex.clone();
                h.path = norm_ex;
                insert_best(&mut best_by_key, h);
            }
        }

        let mut hits: Vec<SiblingHit> = best_by_key.into_values().collect();
        hits.sort_by(|a, b| {
            Reverse(a.score)
                .cmp(&Reverse(b.score))
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
        });
        let overflow = hits.len().saturating_sub(cap);
        hits.truncate(cap);
        SiblingQueryResult { hits, overflow }
    }
}

fn insert_best(map: &mut HashMap<(String, RelationKind), SiblingHit>, hit: SiblingHit) {
    let k = (hit.path.clone(), hit.kind);
    match map.get(&k) {
        Some(prev) if (prev.score, Reverse(prev.line)) >= (hit.score, Reverse(hit.line)) => {}
        _ => {
            map.insert(k, hit);
        }
    }
}

fn classify_entry(
    e: &IndexedEntry,
    focal_lang: LanguageId,
    focal_sym_kind: Option<SymbolKind>,
    raw_leaf: &str,
) -> SiblingHit {
    let exact = e.symbol.eq_ignore_ascii_case(raw_leaf);
    let (kind, detail, score) = if e.is_test {
        (RelationKind::Test, None, if exact { 80 } else { 75 })
    } else if e.dep_kind == Some(DepKind::TemplateVar) {
        if e.lang == LanguageId::Twig {
            (RelationKind::TwigVar, Some(format!("${}", e.symbol)), 95)
        } else {
            (RelationKind::TemplateVar, Some(e.symbol.clone()), 90)
        }
    } else if is_mirror_impl(focal_lang, focal_sym_kind, e.lang, e.sym_kind, &e.path) {
        (RelationKind::MirrorImpl, None, 88)
    } else if e.sym_kind.is_some() {
        (RelationKind::DupSymbol, None, if exact { 100 } else { 92 })
    } else if e.dep_kind == Some(DepKind::RouteRef) {
        (RelationKind::RouteRef, Some(e.symbol.clone()), 85)
    } else if e.dep_kind == Some(DepKind::SchemaQuery) {
        (RelationKind::SchemaQuery, Some(e.symbol.clone()), 82)
    } else {
        (RelationKind::SameName, None, if exact { 78 } else { 70 })
    };
    SiblingHit {
        path: e.path.clone(),
        line: e.line,
        symbol: e.symbol.clone(),
        kind,
        detail,
        score,
    }
}

fn is_mirror_impl(
    focal_lang: LanguageId,
    focal_kind: Option<SymbolKind>,
    cand_lang: LanguageId,
    cand_kind: Option<SymbolKind>,
    cand_path: &str,
) -> bool {
    let Some(ck) = cand_kind else { return false; };
    let is_schema_lang = |l: LanguageId| matches!(l.family(), LanguageFamily::Database | LanguageFamily::Query);
    if is_schema_lang(focal_lang) != is_schema_lang(cand_lang) {
        return true;
    }
    let is_iface = |k: SymbolKind| matches!(k, SymbolKind::Interface | SymbolKind::Trait);
    let is_impl_type = |k: SymbolKind| matches!(k, SymbolKind::Struct | SymbolKind::Class | SymbolKind::Enum);
    if let Some(fk) = focal_kind
        && ((is_iface(fk) && is_impl_type(ck)) || (is_impl_type(fk) && is_iface(ck)))
    {
        return true;
    }
    let low = cand_path.to_ascii_lowercase();
    focal_lang != cand_lang && (low.contains("/dto/") || low.contains("/models/") || low.contains("/schema"))
}

fn symbol_line_for_scope(file: &FileDepInput, scope: &str) -> Option<usize> {
    file.symbols
        .iter()
        .find(|s| s.qualified_name == scope || s.name == scope)
        .map(|s| s.start_line.max(1))
}

fn clean_path(p: &str) -> String {
    let norm = p.replace('\\', "/");
    norm.strip_prefix("./").unwrap_or(&norm).to_string()
}

fn is_test_path(norm: &str) -> bool {
    let low = norm.to_ascii_lowercase();
    let fname = low.rsplit('/').next().unwrap_or(&low);
    low.starts_with("tests/")
        || low.starts_with("test/")
        || low.contains("/tests/")
        || low.contains("/test/")
        || low.contains("/__tests__/")
        || fname.contains(".test.")
        || fname.contains(".spec.")
        || fname.contains("_test.")
        || fname.contains("_spec.")
        || fname.ends_with("test.php")
        || fname.ends_with("test.java")
        || fname.ends_with("test.kt")
        || fname.ends_with("tests.cs")
}
