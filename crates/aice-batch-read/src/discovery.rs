use aice_find_engine::{FindWalkOpts, WalkOutput, rank_candidates, walk_governed_with_opts};
use aice_governance::{FindOp, Governed, OutputSurface, PipelineRequest, ReadOp, authorize};

use crate::BatchReadPack;
use crate::budget::{count_cl100k_exact, effective_token_budget, resolve_discovery_byte_cap};
use crate::discovery_format::{
    DiscoveryEntry, DiscoveryFmtOpts, build_fd_baseline, format_discovery_json,
    format_discovery_text_with_opts, format_empty_discovery_notice,
};
use crate::gitignore::{filter_walk_output_with_dirs, to_rel_posix};
use crate::glob::{glob_matches, glob_matches_case_insensitive};
use crate::regex_compile::compile_slash_regex;
use crate::search_validate::{
    error_pack_with_mode, format_missing_targets_note, partition_explicit_targets,
};

pub(crate) fn walk_to_entries_with_dirs(
    governed: &Governed,
    mut walk: WalkOutput,
    query: Option<&str>,
    explicit_targets: &[String],
    dirs_only: bool,
) -> (Vec<DiscoveryEntry>, Vec<String>) {
    filter_walk_output_with_dirs(governed, &mut walk, explicit_targets, dirs_only);
    let root = governed.project_root();

    let mut all_entries: Vec<DiscoveryEntry> = walk
        .files
        .into_iter()
        .filter(|f| !f.is_binary)
        .map(|f| DiscoveryEntry {
            rel_path: to_rel_posix(root, &f.path),
            lines: f.line_count,
            bytes: f.byte_size,
        })
        .collect();
    all_entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    all_entries.dedup_by(|a, b| a.rel_path == b.rel_path);

    let mut boundary_dirs: Vec<String> = walk
        .boundary_dirs
        .into_iter()
        .map(|d| to_rel_posix(root, &d))
        .filter(|s| !s.is_empty())
        .collect();
    boundary_dirs.sort();
    boundary_dirs.dedup();

    let Some(raw_q) = query.map(str::trim).filter(|s| !s.is_empty()) else {
        return (all_entries, boundary_dirs);
    };

    let filtered = filter_entries_by_query(&all_entries, raw_q, explicit_targets);
    (filtered, Vec::new())
}

fn normalize_rel_prefix(raw: &str) -> String {
    let norm = raw.replace('\\', "/");
    let mut s = norm.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.trim_matches('/').to_string()
}

fn strip_leading_dot_slashes(raw: &str) -> String {
    let norm = raw.replace('\\', "/");
    let mut s = norm.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.to_string()
}

fn strip_target_prefix<'a>(rel_path: &'a str, targets: &[String]) -> Option<&'a str> {
    for t in targets {
        let pfx = normalize_rel_prefix(t);
        if !pfx.is_empty()
            && pfx != "."
            && let Some(rest) = rel_path.strip_prefix(&format!("{pfx}/"))
        {
            return Some(rest);
        }
    }
    None
}

fn filter_entries_by_query(
    entries: &[DiscoveryEntry], raw_q: &str, explicit_targets: &[String],
) -> Vec<DiscoveryEntry> {
    if raw_q.starts_with('/') && raw_q.len() >= 2 && let Ok(rx) = compile_slash_regex(raw_q) {
        return entries.iter().filter(|e| rx.is_match(&e.rel_path)).cloned().collect();
    }
    let clean_q = strip_leading_dot_slashes(raw_q);
    let q_str = clean_q.as_str();
    if q_str.contains('*') || q_str.contains('?') || q_str.contains('[') {
        let has_slash = q_str.contains('/');
        let run_glob = |matcher: fn(&str, &str) -> bool| -> Vec<DiscoveryEntry> {
            entries.iter().filter(|e| {
                if has_slash {
                    matcher(q_str, &e.rel_path)
                        || strip_target_prefix(&e.rel_path, explicit_targets).is_some_and(|sub| matcher(q_str, sub))
                } else {
                    let base = e.rel_path.rsplit('/').next().unwrap_or(&e.rel_path);
                    matcher(q_str, base) || matcher(q_str, &e.rel_path)
                }
            }).cloned().collect()
        };
        let mut matched = run_glob(glob_matches);
        if matched.is_empty() { matched = run_glob(glob_matches_case_insensitive); }
        matched.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        return matched;
    }
    let q_low = q_str.to_ascii_lowercase();
    let mut sub: Vec<DiscoveryEntry> = entries
        .iter().filter(|e| e.rel_path.to_ascii_lowercase().contains(&q_low)).cloned().collect();
    if !sub.is_empty() {
        sub.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        return sub;
    }
    let paths: Vec<String> = entries.iter().map(|e| e.rel_path.clone()).collect();
    rank_candidates(q_str, &paths).into_iter().filter(|m| m.score >= 0.35)
        .filter_map(|m| entries.iter().find(|e| e.rel_path == m.target).cloned()).collect()
}

pub fn format_find_pack(governed: &Governed, walk: WalkOutput, op: &FindOp) -> BatchReadPack {
    let query_opt = op.pattern.clone().or_else(|| op.search.clone());
    let (eff_walk, eff_targets) = rewalk_backslash_targets(
        governed, &op.targets, op.depth, op.dirs_only, op.full, query_opt.clone(),
    ).unwrap_or_else(|| (walk, op.targets.clone()));
    let (valid_targets, missing) = match partition_explicit_targets(governed, &eff_targets) {
        Ok(pair) => pair,
        Err(msg) => return error_pack_with_mode("<workspace-files>", msg, false, true),
    };
    let query = query_opt.as_deref().filter(|s| !s.trim().is_empty());
    let mut pack = finish_discovery_pack(
        governed, eff_walk, query, &valid_targets, op.depth, op.dirs_only, op.full, op.max_tokens, op.json,
        &missing, false,
    );
    pack.stderr_output = format_missing_targets_note(&missing);
    pack
}

pub fn execute_files_only(governed: &Governed, op: &ReadOp) -> Result<BatchReadPack, String> {
    let mut missing = Vec::new();
    let (walk, eff_targets) = if let Some(pair) = rewalk_backslash_targets(
        governed,
        &op.targets,
        op.depth,
        false,
        op.full,
        op.search.clone(),
    ) {
        pair
    } else {
        let (valid, miss) = match partition_explicit_targets(governed, &op.targets) {
            Ok(pair) => pair,
            Err(msg) => return Ok(error_pack_with_mode("<workspace-files>", msg, false, true)),
        };
        missing = miss;
        let opts = FindWalkOpts {
            max_depth: op.depth,
            dirs_only: false,
            include_hidden: op.full,
            skip_lockfiles: true,
            include_binary: false,
            probe_binary: true,
            measure_lines: true,
            query: op.search.clone(),
            explicit_targets: valid.clone(),
            walk_project_root_if_untargeted: true,
        };
        (walk_governed_with_opts(governed, &opts).map_err(|e| e.to_string())?, valid)
    };
    let query = op.search.as_deref().filter(|s| !s.trim().is_empty());
    let mut pack = finish_discovery_pack(
        governed, walk, query, &eff_targets, op.depth, false, op.full, op.max_tokens, op.json, &missing, true,
    );
    pack.stderr_output = format_missing_targets_note(&missing);
    Ok(pack)
}

#[allow(clippy::too_many_arguments)]
fn finish_discovery_pack(
    governed: &Governed,
    walk: WalkOutput,
    query: Option<&str>,
    targets: &[String],
    depth: Option<usize>,
    dirs_only: bool,
    full: bool,
    max_tokens_opt: Option<usize>,
    json: bool,
    missing: &[String],
    emit_empty_notice: bool,
) -> BatchReadPack {
    let (entries, boundary_dirs) =
        walk_to_entries_with_dirs(governed, walk, query, targets, dirs_only);
    let max_tokens = effective_token_budget(governed.surface(), max_tokens_opt);
    let raw_baseline = build_fd_baseline(&entries, &boundary_dirs);
    let is_mcp = governed.surface() == OutputSurface::Mcp;
    let miss_note = format_missing_targets_note(missing);
    let err_reserve = if miss_note.is_empty() { 0 } else { miss_note.trim().len().saturating_add(1) };
    let max_bytes = resolve_discovery_byte_cap(governed.surface(), full, json, max_tokens_opt, err_reserve);
    let fmt_opts = DiscoveryFmtOpts { depth, max_tokens, max_bytes, dirs_only, is_mcp };
    let emitted = if json {
        format_discovery_json(governed.project_root(), &entries)
    } else if entries.is_empty() && boundary_dirs.is_empty() {
        if is_mcp || emit_empty_notice {
            format_empty_discovery_notice(query, targets, fmt_opts)
        } else {
            String::new()
        }
    } else {
        format_discovery_text_with_opts(&entries, &boundary_dirs, fmt_opts)
    };
    let is_truncated = !json
        && (emitted.starts_with("// +")
            || emitted.contains("\n// +")
            || emitted.trim_end() == "// ..."
            || emitted.ends_with("\n// ...\n")
            || (emitted.is_empty() && (!entries.is_empty() || !boundary_dirs.is_empty())));
    let realistic_native_payload = is_truncated.then(|| delivered_discovery_baseline(&emitted));
    let read_flags = crate::inline_cap_meta::collect_output_flags(
        is_truncated, false, false, false, &emitted, Some("sel:find"),
    );
    BatchReadPack {
        raw_baseline, emitted_output: emitted, file_label: "<workspace-files>".to_string(),
        stderr_output: String::new(), exit_code: 0, realistic_native_payload, multi_files: Vec::new(),
        language: Some("Multi".to_string()), is_search_mode: false, is_files_mode: true,
        has_expanded_context: true, preserved_trivia_tokens: 0, wasted_input_tokens: None, read_flags,
    }
}

fn strip_line_count_suffix(item: &str) -> &str {
    if let Some((head, tail)) = item.rsplit_once(" (")
        && tail.len() >= 3
        && tail.ends_with("L)")
        && tail[..tail.len() - 2].bytes().all(|b| b.is_ascii_digit())
    {
        return head;
    }
    item
}

fn delivered_discovery_baseline(emitted: &str) -> String {
    let (mut body_lines, mut fd_lines) = (Vec::new(), Vec::new());
    for line in emitted.lines() {
        if line.starts_with("// +") || line == "// ..." { continue; }
        body_lines.push(line);
        if let Some((dir, rest)) = line.split_once("/: ") {
            for it in rest.split(", ") { fd_lines.push(format!("{dir}/{}", strip_line_count_suffix(it))); }
        } else {
            for it in line.split(", ") { fd_lines.push(strip_line_count_suffix(it).to_string()); }
        }
    }
    let body = if body_lines.is_empty() { String::new() } else { format!("{}\n", body_lines.join("\n")) };
    let fd = if fd_lines.is_empty() { String::new() } else { format!("{}\n", fd_lines.join("\n")) };
    if count_cl100k_exact(&fd) <= count_cl100k_exact(&body) { fd } else { body }
}

fn normalize_win_target(raw: &str) -> String {
    let trimmed = strip_leading_dot_slashes(raw);
    let clean = trimmed.trim_end_matches('/');
    if clean.is_empty() { ".".to_string() } else { clean.to_string() }
}

fn rewalk_backslash_targets(
    governed: &Governed,
    targets: &[String],
    depth: Option<usize>,
    dirs_only: bool,
    full: bool,
    query: Option<String>,
) -> Option<(WalkOutput, Vec<String>)> {
    if !targets.iter().any(|t| t.contains('\\') && !governed.cwd().join(t).exists()) {
        return None;
    }
    let norm_targets: Vec<String> = targets
        .iter()
        .map(|t| if t.contains('\\') && !governed.cwd().join(t).exists() { normalize_win_target(t) } else { t.clone() })
        .collect();
    let find_op = FindOp { pattern: query.clone(), targets: norm_targets.clone(), target_paths: Vec::new(), depth, dirs_only, search: None, full, max_tokens: None, json: false };
    let find_gov = authorize(PipelineRequest::new(find_op, governed.cwd().to_path_buf(), governed.surface())).ok()?;
    let opts = FindWalkOpts {
        max_depth: depth, dirs_only, include_hidden: full, skip_lockfiles: true, include_binary: false,
        probe_binary: true, measure_lines: true, query, explicit_targets: norm_targets.clone(),
        walk_project_root_if_untargeted: false,
    };
    Some((walk_governed_with_opts(find_gov.state(), &opts).ok()?, norm_targets))
}

pub fn walk_project_root(governed: &Governed, measure_lines: bool) -> Option<WalkOutput> {
    let find_op = FindOp { pattern: None, targets: Vec::new(), target_paths: Vec::new(), depth: None, dirs_only: false, search: None, full: false, max_tokens: None, json: false };
    let find_gov = authorize(PipelineRequest::new(find_op, governed.project_root().to_path_buf(), governed.surface())).ok()?;
    let opts = FindWalkOpts { walk_project_root_if_untargeted: true, include_binary: false, measure_lines, ..FindWalkOpts::default() };
    let mut walk = walk_governed_with_opts(find_gov.state(), &opts).ok()?;
    filter_walk_output_with_dirs(governed, &mut walk, &[], false);
    Some(walk)
}
