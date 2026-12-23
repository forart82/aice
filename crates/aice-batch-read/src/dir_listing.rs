use std::path::Path;

use aice_find_engine::{FindWalkOpts, walk_governed_with_opts};
use aice_governance::{Governed, OutputSurface, ReadOp};
use aice_lang_registry::LanguageId;

use crate::budget::{DEFAULT_MCP_MULTI_BYTE_BUDGET, effective_token_budget};
use crate::discovery::walk_to_entries_with_dirs;
use crate::discovery_format::{
    DiscoveryFmtOpts, build_fd_baseline, format_discovery_text_with_opts,
    format_empty_discovery_notice,
};
use crate::matcher::ResolvedTarget;
use crate::render_single::{SingleRenderResult, err_result};
use crate::selector::{ParsedTargetSpec, TargetSelector};

/// Returns true when every requested target is a bare directory (or `<dir>:files`) and the op
/// does not explicitly request `--full`, `--outline`, `--outline-target`, or `--symbol`.
pub(crate) fn should_route_all_dirs_to_files_only(
    specs: &[ParsedTargetSpec],
    op: &ReadOp,
    cwd: &Path,
) -> bool {
    if op.symbol.is_some() || specs.is_empty() {
        return false;
    }
    let mut saw_files = false;
    let mut all_bare_dirs = true;
    for sp in specs {
        let p = Path::new(&sp.file_path);
        let abs = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
        if !abs.is_dir() {
            return false;
        }
        match sp.selectors.as_slice() {
            [TargetSelector::Full] => {}
            [TargetSelector::Symbol(s)] if s.name.eq_ignore_ascii_case("files") => {
                saw_files = true;
            }
            _ => {
                all_bare_dirs = false;
            }
        }
    }
    if saw_files {
        return true;
    }
    all_bare_dirs && !op.full && !op.outline && !op.outline_target
}

/// Returns true when a resolved directory target should be kept as a compact directory listing
/// instead of being exploded into dozens of individual file targets.
pub(crate) fn should_keep_dir_as_listing(target: &ResolvedTarget, op: &ReadOp) -> bool {
    target.is_dir
        && !op.full
        && !op.outline
        && !op.outline_target
        && target
            .spec
            .selectors
            .iter()
            .all(|s| matches!(s, TargetSelector::Full))
}

/// Renders a bare directory target inside a mixed `file + dir/` read as a compact directory
/// listing matching single-dir `aice read dir/` behavior (never exploding files into stubs).
pub(crate) fn render_dir_listing_target(
    governed: &Governed,
    target: &ResolvedTarget,
    op: &ReadOp,
) -> SingleRenderResult {
    let dir_target = if target.rel_path.is_empty() {
        ".".to_string()
    } else {
        target.rel_path.clone()
    };
    let opts = FindWalkOpts {
        max_depth: op.depth,
        dirs_only: false,
        include_hidden: op.full,
        skip_lockfiles: true,
        include_binary: false,
        probe_binary: true,
        measure_lines: true,
        query: None,
        explicit_targets: vec![dir_target.clone()],
        walk_project_root_if_untargeted: false,
    };
    let walk = match walk_governed_with_opts(governed, &opts) {
        Ok(w) => w,
        Err(e) => return err_result(e.to_string(), None),
    };
    let explicit = [dir_target.clone()];
    let (entries, boundary_dirs) = walk_to_entries_with_dirs(governed, walk, None, &explicit, false);
    let raw_baseline = build_fd_baseline(&entries, &boundary_dirs);
    let surface = governed.surface();
    let is_mcp = surface == OutputSurface::Mcp;
    let max_tokens = effective_token_budget(surface, op.max_tokens);
    let fmt_opts = DiscoveryFmtOpts {
        depth: op.depth,
        max_tokens,
        max_bytes: Some(DEFAULT_MCP_MULTI_BYTE_BUDGET),
        dirs_only: false,
        is_mcp,
    };
    let listing = if entries.is_empty() && boundary_dirs.is_empty() {
        format_empty_discovery_notice(None, &explicit, fmt_opts)
    } else {
        format_discovery_text_with_opts(&entries, &boundary_dirs, fmt_opts)
    };
    let clean_dir = dir_target.trim_end_matches('/');
    let header = if clean_dir == "." {
        "// dir: .\n".to_string()
    } else {
        format!("// dir: {clean_dir}/\n")
    };
    let mut emitted = format!("{header}{listing}");
    if !emitted.ends_with('\n') {
        emitted.push('\n');
    }
    SingleRenderResult {
        header,
        raw_baseline,
        realistic_native: None,
        emitted,
        outline_text: String::new(),
        lang: LanguageId::PlainText,
        error: None,
        wasted_payload: None,
        native_alt: None,
        auto_outlined: false,
        emitted_ir: false,
        is_outline: false,
    }
}
