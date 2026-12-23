pub(crate) mod aice_project;
pub(crate) mod aice_project_domain;
pub(crate) mod aice_project_mid;
pub(crate) mod aice_project_slice;
pub(crate) mod aice_project_sql;
pub mod aice_project_util;
pub mod budget;
pub mod budget_fill;
pub(crate) mod budget_fill_cand;
pub(crate) mod coalesce;
pub mod context_frame;
pub mod discovery;
pub mod discovery_format;
pub(crate) mod enrich_ctx;
pub mod gitignore;
pub mod glob;
pub(crate) mod glob_expand;
pub(crate) mod idiom_fold;
pub(crate) mod import_summary;
pub(crate) mod inline_cap;
mod inline_cap_meta;
pub(crate) mod intra_transpile;
pub(crate) mod intra_wrap;
pub(crate) mod matcher;
pub(crate) mod outline_fmt;
pub(crate) mod read_enrich;
pub mod regex_compile;
pub(crate) mod regex_mini;
pub(crate) mod regex_parse;
pub(crate) mod render_json;
pub(crate) mod render_large;
pub(crate) mod render_large_outline;
pub(crate) mod render_large_stream;
pub(crate) mod render_selector;
pub(crate) mod render_single;
pub(crate) mod renderer;
pub mod search;
pub(crate) mod search_adapt;
pub(crate) mod search_aice;
pub(crate) mod search_aice_check;
pub(crate) mod search_enrich;
pub(crate) mod search_glob;
pub(crate) mod search_json;
pub(crate) mod search_json_hits;
pub(crate) mod search_large;
pub mod search_rank;
pub(crate) mod search_validate;
pub mod selector;
pub mod topo_cache;
pub(crate) mod topo_order;
pub(crate) mod transpile;
pub(crate) mod transpile_guard;
pub(crate) mod transpile_helpers;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use aice_governance::{AuthorizedPath, Governed, OperationKind, OperationTargets, ReadOp};

/// Session-scoped Tier-B idiom tracking map (`idiom_name -> (content_hash, bytes_emitted_since_seen)`).
/// Shared with persistent MCP sessions (`McpSessionState.seen_idioms`).
pub type SeenIdiomsMap = HashMap<String, (u64, usize)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchReadPack {
    pub raw_baseline: String,
    pub emitted_output: String,
    pub file_label: String,
    pub stderr_output: String,
    pub exit_code: i32,
    pub realistic_native_payload: Option<String>,
    pub multi_files: Vec<String>,
    pub language: Option<String>,
    pub is_search_mode: bool,
    pub is_files_mode: bool,
    pub has_expanded_context: bool,
    pub preserved_trivia_tokens: usize,
    pub wasted_input_tokens: Option<usize>,
    pub read_flags: Vec<String>,
}

pub(crate) fn verify_authorized_targets(
    governed: &Governed,
    expected_kind: OperationKind,
    expected: &[PathBuf],
    has_raw_targets: bool,
) -> Result<(), String> {
    if governed.op_kind() != expected_kind {
        return Err(format!(
            "governance op_kind mismatch: expected {:?}, got {:?}",
            expected_kind,
            governed.op_kind()
        ));
    }
    let authorized = governed.authorized_paths();
    if has_raw_targets && authorized.is_empty() {
        return Err(
            "governance rejected operation: targets present with empty authorized_paths"
                .to_string(),
        );
    }
    if authorized.len() != expected.len() {
        return Err(format!(
            "governance target mismatch: {} authorized vs {} requested",
            authorized.len(),
            expected.len()
        ));
    }
    for target in expected {
        if target.as_os_str().is_empty() {
            return Err("governance rejected empty target path".to_string());
        }
        if !target_matches_authorized(target, authorized, governed.cwd()) {
            return Err(format!(
                "governance rejected unauthorized target: {}",
                target.display()
            ));
        }
    }
    Ok(())
}

fn target_matches_authorized(
    target: &Path,
    authorized: &[AuthorizedPath],
    cwd: &Path,
) -> bool {
    if target.as_os_str().is_empty() {
        return false;
    }
    let resolved = if target.is_absolute() {
        target.to_path_buf()
    } else {
        cwd.join(target)
    };
    authorized
        .iter()
        .any(|ap| ap.requested == resolved || ap.canonical == resolved)
}

/// Wave 1+ contract: takes `&Governed` (never `&AdminGoverned`).
/// Resolves all read targets strictly from `governed.authorized_paths()`.
pub fn execute_batch_read(governed: &Governed, op: &ReadOp) -> Result<BatchReadPack, String> {
    execute_batch_read_with_session(governed, op, None)
}

/// Executes a governed batch read while threading optional persistent Tier-B idiom session state.
pub fn execute_batch_read_with_session(
    governed: &Governed,
    op: &ReadOp,
    seen_idioms: Option<&mut SeenIdiomsMap>,
) -> Result<BatchReadPack, String> {
    let expected = op.target_paths_in_dir(governed.cwd());
    let has_raw = !op.targets.is_empty() || !op.target_paths.is_empty();
    verify_authorized_targets(governed, OperationKind::Read, &expected, has_raw)?;

    if op.files_only {
        return discovery::execute_files_only(governed, op);
    }
    if op.search.is_some() {
        return search::execute_read_search_with_session(governed, op, seen_idioms);
    }

    let specs: Vec<_> = op
        .targets
        .iter()
        .map(|t| selector::parse_target_spec_in_dir(t, governed.cwd()))
        .collect();
    if op.symbol.is_none() && !specs.is_empty() && all_dir_files_specs(&specs, governed.cwd()) {
        let mut files_op = op.clone();
        files_op.files_only = true;
        files_op.targets = specs.into_iter().map(|s| s.file_path).collect();
        return discovery::execute_files_only(governed, &files_op);
    }
    let label = if let Some(first) = governed.authorized_paths().first() {
        first.requested.display().to_string()
    } else if specs.is_empty() {
        governed.project_root().display().to_string()
    } else {
        specs[0].file_path.clone()
    };
    Ok(renderer::render_pack_with_session(governed, &specs, op, label, seen_idioms))
}

fn all_dir_files_specs(specs: &[selector::ParsedTargetSpec], cwd: &Path) -> bool {
    let mut saw_files = false;
    for sp in specs {
        let p = Path::new(&sp.file_path);
        let abs = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
        if !abs.is_dir() {
            return false;
        }
        match sp.selectors.as_slice() {
            [selector::TargetSelector::Full] => {}
            [selector::TargetSelector::Symbol(s)] if s.name.eq_ignore_ascii_case("files") => {
                saw_files = true;
            }
            _ => return false,
        }
    }
    saw_files
}
