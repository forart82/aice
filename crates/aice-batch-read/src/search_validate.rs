use std::path::{Path, PathBuf};

use aice_ast_engine::EngineRegistry;
use aice_governance::{Governed, OutputSurface, split_target_selector_in_dir};
use aice_lang_registry::{AdapterLookup, LanguageId};

use crate::BatchReadPack;
use crate::budget::{DEFAULT_CLI_AGENT_BYTE_BUDGET, DEFAULT_MCP_MULTI_BYTE_BUDGET, is_cli_agent_or_non_tty, is_coding_agent_env};
use crate::glob_expand::is_glob_pattern;
use crate::regex_compile::{
    CompiledPattern, compile_search_pattern_with_warning, compile_slash_regex,
};
use crate::selector::{TargetSelector, parse_target_spec_in_dir};

pub(crate) struct ValidatedQuery {
    pub compiled: CompiledPattern,
    pub hint: String,
}

pub(crate) fn smart_case_insensitive(raw: &str) -> bool {
    let mut escaped = false;
    for ch in raw.chars() {
        if escaped {
            escaped = false;
            if matches!(ch, 'D' | 'W' | 'S' | 'B') {
                continue;
            }
        } else if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch.is_uppercase() {
            return false;
        }
    }
    true
}

pub(crate) fn compile_search_query(raw: &str) -> Result<ValidatedQuery, String> {
    if raw.is_empty() {
        return Err("Search pattern cannot be empty".to_string());
    }
    let smart_ci = smart_case_insensitive(raw);
    if let Some(after_lead) = raw.strip_prefix('/') {
        if looks_like_closed_slash_regex(raw) {
            let compiled = compile_slash_regex(raw)
                .map_err(|e| format!("Invalid regex '{raw}': {e}"))?;
            return Ok(ValidatedQuery {
                compiled,
                hint: String::new(),
            });
        }
        if !after_lead.contains('/') {
            return Ok(ValidatedQuery {
                compiled: CompiledPattern::literal(raw, smart_ci, false),
                hint: format!(
                    "Hint: unclosed '/' in search pattern '{raw}'; treated as literal.\n"
                ),
            });
        }
        let (compiled, warn) = compile_search_pattern_with_warning(raw, smart_ci);
        return Ok(ValidatedQuery {
            compiled,
            hint: warn.unwrap_or_default(),
        });
    }
    let (compiled, warn) = compile_search_pattern_with_warning(raw, smart_ci);
    Ok(ValidatedQuery {
        compiled,
        hint: warn.unwrap_or_default(),
    })
}

fn looks_like_closed_slash_regex(raw: &str) -> bool {
    let Some(last_slash) = raw.rfind('/') else {
        return false;
    };
    if last_slash == 0 {
        return false;
    }
    let flags = &raw[last_slash + 1..];
    if !flags.chars().all(|c| matches!(c, 'i' | 'm' | 'g')) {
        return false;
    }
    let body = &raw[1..last_slash];
    let bytes = body.as_bytes();
    let (mut i, mut escaped, mut in_class) = (0usize, false, false);
    while i < bytes.len() {
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match bytes[i] {
            b'\\' => escaped = true,
            b'[' if !in_class => in_class = true,
            b']' if in_class => in_class = false,
            b'/' if !in_class => return false,
            _ => {}
        }
        i += 1;
    }
    true
}

pub(crate) fn partition_explicit_targets(
    governed: &Governed,
    targets: &[String],
) -> Result<(Vec<String>, Vec<String>), String> {
    let mut existing = Vec::with_capacity(targets.len());
    let mut missing = Vec::new();
    for raw in targets {
        if raw.is_empty() || raw == "." || is_glob_pattern(raw) {
            existing.push(raw.clone());
            continue;
        }
        let resolved = resolve_target_path(governed.cwd(), raw);
        if path_entry_exists(&resolved) {
            existing.push(raw.clone());
            continue;
        }
        if raw.contains('\\') {
            let norm = raw.replace('\\', "/");
            let alt = resolve_target_path(governed.cwd(), &norm);
            if path_entry_exists(&alt) {
                existing.push(raw.clone());
                continue;
            }
        }
        if let Some(base) = strip_existing_selector_target(raw, governed.cwd()) {
            if !existing.iter().any(|e| e == &base) {
                existing.push(base);
            }
            continue;
        }
        missing.push(raw.clone());
    }
    if missing.is_empty() {
        return Ok((existing, missing));
    }
    if targets.len() <= 1 || existing.is_empty() {
        let mut msg = format!("Target path does not exist: {}", missing[0]);
        if let Some(sug) = crate::target_suggest::suggest_missing_target_siblings(governed, &missing[0]) {
            msg.push_str(&format!(". {sug}"));
        }
        return Err(msg);
    }
    Ok((existing, missing))
}

pub(crate) fn format_missing_targets_note(missing: &[String]) -> String {
    if missing.is_empty() {
        String::new()
    } else {
        format!("// note: skipped missing path(s): {}\n", missing.join(", "))
    }
}

pub(crate) fn cap_surface_search_output(
    surface: OutputSurface,
    full: bool,
    _raw: bool,
    json: bool,
    has_max_tokens: bool,
    stderr_output: &str,
    emitted: &mut String,
) -> bool {
    if json || has_max_tokens {
        return false;
    }
    let err_res = if stderr_output.trim().is_empty() { 0 } else { stderr_output.trim().len() + 1 };
    let (cap, footer) = if surface == OutputSurface::Mcp {
        (
            DEFAULT_MCP_MULTI_BYTE_BUDGET.saturating_sub(err_res),
            "\n// ... [search capped at 8.8KB for MCP inline safety; narrow pattern or pass paths]\n",
        )
    } else if !full && is_cli_agent_or_non_tty() {
        let footer = if is_coding_agent_env() {
            "\n// ... [search capped at 8.8KB for CLI inline safety; narrow pattern or pass paths]\n"
        } else {
            "\n// ... [search capped at 8.8KB for CLI inline safety; narrow pattern or pass --full]\n"
        };
        (DEFAULT_CLI_AGENT_BYTE_BUDGET.saturating_sub(err_res), footer)
    } else {
        return false;
    };
    if emitted.len() <= cap {
        return false;
    }
    *emitted = cap_search_with_footer(emitted, cap, footer);
    true
}

fn cap_search_with_footer(text: &str, max_bytes: usize, footer: &str) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let avail = max_bytes.saturating_sub(footer.len());
    let mut end = avail.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    if let Some(nl) = text[..end].rfind('\n') {
        end = nl;
    }
    format!("{}{footer}", &text[..end])
}

fn strip_existing_selector_target(raw: &str, cwd: &Path) -> Option<String> {
    let (base, sel) = split_target_selector_in_dir(raw, cwd);
    let _sel = sel?;
    if base.is_empty() || base == raw {
        return None;
    }
    let spec = parse_target_spec_in_dir(raw, cwd);
    let all_strippable = !spec.selectors.is_empty()
        && spec.selectors.iter().all(|s| {
            matches!(
                s,
                TargetSelector::LineRange { .. }
                    | TargetSelector::Outline
                    | TargetSelector::OutlineRange { .. }
                    | TargetSelector::Imports
                    | TargetSelector::Symbol(_)
            )
        });
    if !all_strippable {
        return None;
    }
    let resolved = resolve_target_path(cwd, &spec.file_path);
    path_entry_exists(&resolved).then_some(spec.file_path)
}

fn path_entry_exists(p: &Path) -> bool { std::fs::metadata(p).is_ok() || std::fs::read_link(p).is_ok() }

fn resolve_target_path(cwd: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) }
}

pub(crate) fn error_pack_with_mode(
    file_label: &str, mut stderr: String, is_search_mode: bool, is_files_mode: bool,
) -> BatchReadPack {
    if !stderr.is_empty() && !stderr.ends_with('\n') { stderr.push('\n'); }
    BatchReadPack {
        raw_baseline: String::new(), emitted_output: String::new(), file_label: file_label.to_string(),
        stderr_output: stderr, exit_code: 1, realistic_native_payload: None, multi_files: Vec::new(),
        language: Some("Multi".to_string()), is_search_mode, is_files_mode, has_expanded_context: true,
        preserved_trivia_tokens: 0, wasted_input_tokens: None, read_flags: Vec::new(),
    }
}

pub(crate) fn filter_lines_by_symbol(
    registry: &EngineRegistry,
    lang: LanguageId,
    src: &str,
    sym_name: &str,
    matched_lines: &[usize],
) -> Vec<usize> {
    let Some(adapter) = registry.adapter(lang) else {
        return Vec::new();
    };
    let Ok(tree) = adapter.parse_cst(src) else {
        return Vec::new();
    };
    let syms = adapter.extract_symbols(&tree, src);
    let q_low = sym_name.to_ascii_lowercase();
    let matching_spans: Vec<(usize, usize)> = syms
        .into_iter()
        .filter(|s| {
            s.name.eq_ignore_ascii_case(&q_low)
                || s.qualified_name.eq_ignore_ascii_case(&q_low)
                || s.qualified_name.to_ascii_lowercase().contains(&q_low)
        })
        .map(|s| (s.start_line, s.end_line))
        .collect();
    matched_lines
        .iter()
        .copied()
        .filter(|&ln| matching_spans.iter().any(|&(s, e)| ln >= s && ln <= e))
        .collect()
}
