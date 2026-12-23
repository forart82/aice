use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use aice_ast_engine::EngineRegistry;
use aice_ast_engine::dep_graph::{
    CallerHit, FileDepInput, find_workspace_callers, find_workspace_uses,
};
use aice_ast_engine::element_index::ElementIndex;
use aice_ast_engine::git_meta::{GitBudget, PER_CALL_TIMEOUT_MS, has_git_root};
use aice_governance::Governed;
use aice_idioms::{
    IdiomOccurrence, IdiomSet, find_sibling_idiom_occurrences, index_idiom_occurrences,
    load_project_idioms,
};
use aice_lang_registry::{LanguageId, RelationKind, SiblingHit, SymbolKind, SymbolNode};

use crate::context_frame::{
    MAX_ALSO_IN, RelationItem, callers_to_relations, uses_to_relations,
};
use crate::topo_cache::get_or_parse_dep_input;
use crate::topo_order::collect_workspace_text_paths;

const MAX_ENRICH_WS_FILES: usize = 2_000;
const MAX_IDIOM_INDEX_FILES: usize = 256;
pub(crate) const READ_ENRICH_WALL_BUDGET_MS: u64 = 200;

#[derive(Default)]
pub(crate) struct RelationBundle {
    pub uses: Vec<RelationItem>,
    pub uses_overflow: usize,
    pub used_by: Vec<RelationItem>,
    pub used_by_overflow: usize,
    pub also_in: Vec<SiblingHit>,
    pub also_in_overflow: usize,
}

pub(crate) struct WorkspaceEnrichCtx {
    pub project_root: PathBuf,
    pub ws_inputs: Vec<FileDepInput>,
    ws_files: Vec<(String, PathBuf)>,
    pub element_index: ElementIndex,
    pub idioms: IdiomSet,
    idiom_index: Option<BTreeMap<String, Vec<IdiomOccurrence>>>,
    pub has_git: bool,
    pub git_budget: GitBudget,
    deadline: Option<Instant>,
}

impl WorkspaceEnrichCtx {
    pub(crate) fn empty(project_root: PathBuf) -> Self {
        Self::empty_with_idioms(project_root, IdiomSet::default())
    }

    fn empty_with_idioms(project_root: PathBuf, idioms: IdiomSet) -> Self {
        Self {
            project_root, ws_inputs: Vec::new(), ws_files: Vec::new(),
            element_index: ElementIndex::default(), idioms, idiom_index: None,
            has_git: false, git_budget: GitBudget::default(), deadline: None,
        }
    }

    pub(crate) fn idioms_only(governed: &Governed) -> Self {
        let project_root = governed.project_root().to_path_buf();
        let idioms = if governed.config().idioms_enabled {
            load_project_idioms(&project_root).unwrap_or_default()
        } else { IdiomSet::default() };
        Self::empty_with_idioms(project_root, idioms)
    }

    pub(crate) fn is_expired(&self) -> bool {
        self.deadline.is_some_and(|d| Instant::now() >= d)
    }

    pub(crate) fn effective_git_budget(&self) -> Option<GitBudget> {
        let Some(d) = self.deadline else { return Some(self.git_budget); };
        let rem = d.checked_duration_since(Instant::now())?;
        (!rem.is_zero()).then(|| GitBudget::new(rem.min(Duration::from_millis(PER_CALL_TIMEOUT_MS)), rem))
    }

    pub(crate) fn build_with_deadline(
        governed: &Governed,
        registry: &EngineRegistry,
        existing_ws: Option<Vec<FileDepInput>>,
        skip_all: bool,
        deadline: Option<Instant>,
    ) -> Self {
        let project_root = governed.project_root().to_path_buf();
        if skip_all { return Self::empty(project_root); }
        let idioms = if governed.config().idioms_enabled {
            load_project_idioms(&project_root).unwrap_or_default()
        } else { IdiomSet::default() };
        let expired = || deadline.is_some_and(|d| Instant::now() >= d);
        if expired() { return Self::empty_with_idioms(project_root, idioms); }
        let has_git = has_git_root(&project_root).is_some();
        let ws_files = if existing_ws.is_some() && (!idioms.enabled || idioms.idioms.is_empty()) {
            Vec::new()
        } else { collect_workspace_text_paths(governed) };
        // Reserve 60ms of the wall budget for git metadata so large repos don't starve `// git:`.
        let ast_deadline = deadline.and_then(|d| {
            let reserve = Duration::from_millis(60);
            (d.saturating_duration_since(Instant::now()) > reserve).then(|| d - reserve)
        });
        let ast_expired = || ast_deadline.is_some_and(|d| Instant::now() >= d) || expired();
        let mut timed_out = ast_expired();
        let ws_inputs = if let Some(ws) = existing_ws { ws } else if ws_files.len() <= 1 || timed_out { Vec::new() } else {
            let mut out = Vec::new();
            for (rel, abs) in ws_files.iter().take(MAX_ENRICH_WS_FILES) {
                if ast_expired() { timed_out = true; break; }
                if let Some(inp) = get_or_parse_dep_input(rel, abs, registry) { out.push(inp); }
            }
            if timed_out { Vec::new() } else { out }
        };
        let element_index = if timed_out || ast_expired() { ElementIndex::default() } else { ElementIndex::build(&ws_inputs) };
        let git_budget = deadline.map_or_else(GitBudget::default, |d| {
            let rem = d.saturating_duration_since(Instant::now());
            GitBudget::new(rem.min(Duration::from_millis(PER_CALL_TIMEOUT_MS)), rem)
        });
        Self { project_root, ws_inputs, ws_files, element_index, idioms, idiom_index: None, has_git, git_budget, deadline }
    }

    pub(crate) fn symbols_for(&self, rel_path: &str) -> Option<&[SymbolNode]> {
        self.ws_inputs.iter().find(|f| f.path == rel_path).map(|f| f.symbols.as_slice())
    }

    pub(crate) fn sibling_idiom_hits(
        &mut self,
        idiom_name: &str,
        exclude_file: &str,
        exclude_span: Option<(usize, usize)>,
    ) -> Vec<SiblingHit> {
        if !self.idioms.enabled || self.idioms.idioms.is_empty() {
            return Vec::new();
        }
        if self.idiom_index.is_none() {
            let mut owned: Vec<(String, String)> = Vec::new();
            for (rel, abs) in self.ws_files.iter().take(MAX_IDIOM_INDEX_FILES) {
                if let Ok(content) = std::fs::read_to_string(abs) && !content.as_bytes().contains(&0) {
                    owned.push((rel.clone(), content));
                }
            }
            let refs: Vec<(&str, &str)> = owned.iter().map(|(p, c)| (p.as_str(), c.as_str())).collect();
            self.idiom_index = Some(index_idiom_occurrences(&refs, &self.idioms));
        }
        let Some(index) = self.idiom_index.as_ref() else {
            return Vec::new();
        };
        let (occs, _) =
            find_sibling_idiom_occurrences(index, idiom_name, exclude_file, exclude_span, usize::MAX);
        occs.into_iter()
            .map(|o| SiblingHit {
                path: o.file,
                line: o.start_line,
                symbol: o.idiom_name.clone(),
                kind: RelationKind::SameName,
                detail: Some(o.idiom_name),
                score: 84,
            })
            .collect()
    }

    pub(crate) fn query_relations_and_siblings(
        &mut self,
        rel_path: &str,
        lang: LanguageId,
        enclosing_sym: Option<&SymbolNode>,
        query_ident: Option<&str>,
        folded_idioms: &[String],
        exclude_span: Option<(usize, usize)>,
    ) -> RelationBundle {
        if self.is_expired() {
            return RelationBundle::default();
        }
        let mut caller_hits = Vec::new();
        if !self.ws_inputs.is_empty() {
            let bridge_target = matches!(
                lang,
                LanguageId::Twig | LanguageId::Html | LanguageId::Prisma | LanguageId::GraphQl
                    | LanguageId::AnsiSql | LanguageId::PostgreSql | LanguageId::MySql
                    | LanguageId::Sqlite | LanguageId::TSql | LanguageId::DbMigration
            );
            if bridge_target {
                caller_hits = find_workspace_callers(rel_path, None, &self.ws_inputs, &self.project_root);
            } else {
                let sym_q = enclosing_sym.map(|s| s.qualified_name.as_str());
                merge_callers(&mut caller_hits, find_workspace_callers(rel_path, sym_q, &self.ws_inputs, &self.project_root));
                if let Some(qi) = query_ident && sym_q.is_none_or(|sq| !sq.eq_ignore_ascii_case(qi)) {
                    merge_callers(&mut caller_hits, find_workspace_callers(rel_path, Some(qi), &self.ws_inputs, &self.project_root));
                }
            }
        }
        let used_by_paths: HashSet<String> = caller_hits.iter().map(|h| h.caller_path.clone()).collect();
        let (used_by, used_by_overflow) = callers_to_relations(&caller_hits, query_ident);
        let use_hits = if self.ws_inputs.is_empty() || self.is_expired() { Vec::new() }
            else { find_workspace_uses(rel_path, &self.ws_inputs, &self.project_root) };
        let (uses, uses_overflow) = uses_to_relations(&use_hits, &used_by_paths);
        let (also_in, also_in_overflow) = if self.is_expired() { (Vec::new(), 0) } else {
            self.collect_siblings(rel_path, lang, enclosing_sym, query_ident, folded_idioms, exclude_span, &used_by_paths)
        };
        RelationBundle { uses, uses_overflow, used_by, used_by_overflow, also_in, also_in_overflow }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_siblings(
        &mut self,
        rel_path: &str,
        lang: LanguageId,
        enclosing_sym: Option<&SymbolNode>,
        query_ident: Option<&str>,
        folded_idioms: &[String],
        exclude_span: Option<(usize, usize)>,
        used_by_paths: &HashSet<String>,
    ) -> (Vec<SiblingHit>, usize) {
        let mut by_path: HashMap<String, SiblingHit> = HashMap::new();
        let skip_block_name =
            enclosing_sym.is_some_and(|s| s.kind == SymbolKind::Block) && query_ident.is_some();
        if let Some(sym) = enclosing_sym && !skip_block_name {
            let res = self.element_index.query(rel_path, lang, Some(sym.kind), &sym.name, usize::MAX);
            for h in res.hits {
                insert_sibling(&mut by_path, h, used_by_paths);
            }
        }
        if let Some(qi) = query_ident.filter(|q| q.len() >= 2) {
            let res = self.element_index.query(rel_path, lang, None, qi, usize::MAX);
            for h in res.hits {
                insert_sibling(&mut by_path, h, used_by_paths);
            }
        }
        for idiom_name in folded_idioms {
            for h in self.sibling_idiom_hits(idiom_name, rel_path, exclude_span) {
                insert_sibling(&mut by_path, h, used_by_paths);
            }
        }
        let mut hits: Vec<SiblingHit> = by_path.into_values().collect();
        hits.sort_by(|a, b| {
            Reverse(a.score)
                .cmp(&Reverse(b.score))
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
        });
        let overflow = hits.len().saturating_sub(MAX_ALSO_IN);
        hits.truncate(MAX_ALSO_IN);
        (hits, overflow)
    }
}

pub(crate) fn find_enclosing_symbol(syms: &[SymbolNode], line: usize) -> Option<&SymbolNode> {
    syms.iter()
        .filter(|s| s.start_line <= line && line <= s.end_line)
        .min_by_key(|s| {
            let span = s.end_line.saturating_sub(s.start_line);
            let prio = match s.kind {
                SymbolKind::Function | SymbolKind::Method | SymbolKind::Block => 0u8,
                SymbolKind::Class | SymbolKind::Struct | SymbolKind::Interface | SymbolKind::Trait => 1,
                _ => 2,
            };
            (span, prio, s.start_line)
        })
}

fn merge_callers(dst: &mut Vec<CallerHit>, incoming: Vec<CallerHit>) {
    for hit in incoming {
        if let Some(ex) = dst
            .iter_mut()
            .find(|c| c.caller_path == hit.caller_path && c.bridge_tool == hit.bridge_tool)
        {
            for sym in hit.imported_symbols {
                if !ex.imported_symbols.contains(&sym) { ex.imported_symbols.push(sym); }
            }
            for ln in hit.call_lines {
                if !ex.call_lines.contains(&ln) { ex.call_lines.push(ln); }
            }
            ex.call_lines.sort_unstable();
        } else {
            dst.push(hit);
        }
    }
}

fn insert_sibling(
    map: &mut HashMap<String, SiblingHit>,
    hit: SiblingHit,
    used_by_paths: &HashSet<String>,
) {
    if used_by_paths.contains(&hit.path) {
        return;
    }
    match map.get(&hit.path) {
        Some(prev) if (prev.score, Reverse(prev.line)) >= (hit.score, Reverse(hit.line)) => {}
        _ => { map.insert(hit.path.clone(), hit); }
    }
}
