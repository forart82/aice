use std::collections::HashSet;
use std::path::{Path, PathBuf};

use aice_find_engine::{FindWalkOpts, WalkOutput, WalkedFile, walk_governed_with_opts};
use aice_governance::path_guard::is_path_contained;
use aice_governance::{FindOp, Governed, PipelineRequest, authorize};

use crate::gitignore::{filter_walk_output, to_rel_posix};
use crate::glob::{glob_matches, glob_matches_case_insensitive};
use crate::glob_expand::is_glob_pattern;

pub(crate) fn walk_search_targets(
    governed: &Governed,
    eff_targets: &[String],
    full: bool,
) -> Result<WalkOutput, String> {
    let mut path_targets = Vec::new();
    let mut glob_filters = Vec::new();
    for t in eff_targets {
        if is_glob_pattern(t) {
            glob_filters.push(t.clone());
        } else {
            path_targets.push(t.clone());
        }
    }

    if glob_filters.is_empty() {
        let walk_opts = FindWalkOpts {
            include_hidden: full,
            include_binary: true,
            measure_lines: false,
            explicit_targets: eff_targets.to_vec(),
            walk_project_root_if_untargeted: eff_targets.is_empty(),
            ..FindWalkOpts::default()
        };
        let mut walk = walk_governed_with_opts(governed, &walk_opts).map_err(|e| e.to_string())?;
        filter_walk_output(governed, &mut walk, eff_targets);
        return Ok(walk);
    }

    let include_hidden = full || glob_filters.iter().any(|g| has_dot_segment(g));
    let mut all_files: Vec<WalkedFile> = Vec::new();
    let mut explicit_file_paths: HashSet<PathBuf> = HashSet::new();
    let mut has_dir_path_target = false;
    let mut covered_dirs: Vec<PathBuf> = Vec::new();

    for pt in &path_targets {
        let p = resolve_in_cwd(governed.cwd(), pt);
        if let Ok(meta) = std::fs::metadata(&p) {
            if meta.is_dir() {
                has_dir_path_target = true;
                covered_dirs.push(std::fs::canonicalize(&p).unwrap_or(p));
            } else if meta.is_file() {
                explicit_file_paths.insert(std::fs::canonicalize(&p).unwrap_or(p));
            }
        }
    }

    if !path_targets.is_empty() {
        let walk_opts = FindWalkOpts {
            include_hidden,
            include_binary: true,
            measure_lines: false,
            explicit_targets: path_targets.clone(),
            walk_project_root_if_untargeted: false,
            ..FindWalkOpts::default()
        };
        let mut walk = walk_governed_with_opts(governed, &walk_opts).map_err(|e| e.to_string())?;
        filter_walk_output(governed, &mut walk, &path_targets);
        all_files.extend(walk.files);
    }

    let mut extra_prefixes = Vec::new();
    let mut needs_cwd_walk = false;
    for g in &glob_filters {
        match non_glob_prefix(g) {
            Some(pfx) => {
                let abs = resolve_in_cwd(governed.cwd(), &pfx);
                if abs.is_dir()
                    && is_path_contained(&abs, governed.project_root(), &governed.config().allowed_read_roots)
                {
                    let canon = std::fs::canonicalize(&abs).unwrap_or(abs);
                    if !covered_dirs.iter().any(|cd| canon.starts_with(cd)) && !extra_prefixes.contains(&pfx) {
                        extra_prefixes.push(pfx);
                    }
                }
            }
            None => {
                if path_targets.is_empty() {
                    needs_cwd_walk = true;
                }
            }
        }
    }

    let walk_extra = |targets: Vec<String>, untargeted: bool| -> Vec<WalkedFile> {
        let find_op = FindOp {
            pattern: None,
            targets: targets.clone(),
            target_paths: Vec::new(),
            depth: None,
            dirs_only: false,
            search: None,
            full: include_hidden,
            max_tokens: None,
            json: false,
        };
        let Ok(find_gov) = authorize(PipelineRequest::new(
            find_op,
            governed.cwd().to_path_buf(),
            governed.surface(),
        )) else {
            return Vec::new();
        };
        let opts = FindWalkOpts {
            include_hidden,
            include_binary: true,
            measure_lines: false,
            explicit_targets: targets.clone(),
            walk_project_root_if_untargeted: untargeted,
            ..FindWalkOpts::default()
        };
        let Ok(mut w) = walk_governed_with_opts(find_gov.state(), &opts) else {
            return Vec::new();
        };
        filter_walk_output(governed, &mut w, &targets);
        w.files
    };

    if needs_cwd_walk {
        all_files.extend(walk_extra(Vec::new(), true));
    } else if !extra_prefixes.is_empty() {
        all_files.extend(walk_extra(extra_prefixes, false));
    }

    let has_prefixed_glob = glob_filters.iter().any(|g| non_glob_prefix(g).is_some());
    let keep = |wf: &WalkedFile, ci: bool| {
        (!has_dir_path_target && has_prefixed_glob && explicit_file_paths.contains(&wf.path))
            || matches_any_glob(&wf.path, &glob_filters, governed, ci)
    };
    let mut filtered: Vec<WalkedFile> = all_files.iter().filter(|wf| keep(wf, false)).cloned().collect();
    if filtered.is_empty() {
        filtered = all_files.into_iter().filter(|wf| keep(wf, true)).collect();
    }
    let mut all_files = filtered;
    all_files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    all_files.dedup_by(|a, b| a.path == b.path);

    Ok(WalkOutput { files: all_files, boundary_dirs: Vec::new() })
}

fn resolve_in_cwd(cwd: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) }
}

fn has_dot_segment(pat: &str) -> bool {
    pat.replace('\\', "/")
        .split('/')
        .any(|s| s.starts_with('.') && s != "." && s != "..")
}

fn non_glob_prefix(raw: &str) -> Option<String> {
    let norm = raw.replace('\\', "/");
    let clean = norm.trim_start_matches("./");
    let parts: Vec<&str> = clean.split('/').collect();
    if parts.len() <= 1 {
        return None;
    }
    let mut prefix_parts = Vec::new();
    for seg in &parts[..parts.len() - 1] {
        if is_glob_pattern(seg) {
            break;
        }
        prefix_parts.push(*seg);
    }
    if prefix_parts.is_empty() {
        None
    } else {
        Some(prefix_parts.join("/"))
    }
}

fn matches_any_glob(path: &Path, globs: &[String], governed: &Governed, ci: bool) -> bool {
    let matcher = if ci { glob_matches_case_insensitive } else { glob_matches };
    let rel_root = to_rel_posix(governed.project_root(), path);
    let rel_cwd = to_rel_posix(governed.cwd(), path);
    let abs_posix = path.to_string_lossy().replace('\\', "/");
    let base = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    globs.iter().any(|g| {
        let norm = g.replace('\\', "/");
        let clean = norm.trim_start_matches("./");
        if !clean.contains('/') {
            matcher(clean, &base)
        } else if Path::new(clean).is_absolute() {
            matcher(clean, &abs_posix)
        } else {
            matcher(clean, &rel_cwd) || matcher(clean, &rel_root)
        }
    })
}
