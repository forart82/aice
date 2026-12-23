use std::path::Path;

use aice_governance::{
    FindOp, GovernanceError, OutputSurface, PipelineRequest, SearchOp, authorize,
};
use aice_pipeline::{
    DefaultPipelineExecutor, PipelineExecutor, StdoutWriter, meter_and_seal, record_failure_for_cli,
};
use aice_telemetry::TelemetryOpKind;

use crate::cli::CliParseError;
use crate::cli_flags::{parse_usize_opt, take_opt_val};

fn looks_like_leading_dash_pattern(arg: &str) -> bool {
    let is_flag_kv = !arg.chars().any(char::is_whitespace) && !arg.contains('|')
        && arg.strip_prefix("--").and_then(|s| s.split_once('=')).is_some_and(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')));
    !is_flag_kv && arg.chars().any(|c| c.is_whitespace() || matches!(c, '|' | '(' | ')' | '[' | ']' | '{' | '}' | '*' | '+' | '?' | '^' | '$' | '\\'))
}

fn escape_regex_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        if matches!(ch, '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '/') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn parse_search_args(args: &[String]) -> Result<SearchOp, CliParseError> {
    let (mut positionals, mut explicit_targets) = (Vec::new(), Vec::new());
    let (mut context_lines, mut line_numbers, mut symbol) = (None, false, None);
    let (mut search_pat, mut files_with_matches, mut full) = (None, false, false);
    let (mut max_tokens, mut json, mut stats) = (None, false, false);
    let (mut ignore_case, mut fixed_strings) = (false, false);
    let (mut i, mut past_dd) = (0, false);

    while i < args.len() {
        let arg = args[i].as_str();
        if !past_dd && arg == "--" {
            past_dd = true;
        } else if !past_dd && arg.starts_with('-') {
            match arg {
                "-n" | "--line-number" => line_numbers = true,
                "-l" | "--files-with-matches" | "--files" => files_with_matches = true,
                "-i" | "--ignore-case" => ignore_case = true,
                "-F" | "--fixed-strings" => fixed_strings = true,
                "-E" | "--extended-regexp" | "-H" | "--with-filename" | "-r" | "-R" | "--recursive" => {}
                "--full" => full = true,
                "--json" => json = true,
                "--stats" => stats = true,
                "-C" | "--context" | "-A" | "-B" | "--after-context" | "--before-context" => {
                    let n = parse_usize_opt(args, &mut i, arg)?;
                    context_lines = Some(context_lines.unwrap_or(0).max(n));
                }
                "--max-tokens" => max_tokens = Some(parse_usize_opt(args, &mut i, "--max-tokens")?),
                "-s" | "--symbol" => symbol = Some(take_opt_val(args, &mut i, "-s/--symbol")?),
                "-e" | "--regexp" | "-p" | "--pattern" | "--search" => {
                    search_pat = Some(take_opt_val(args, &mut i, arg)?);
                }
                "-f" | "--file" | "--path" => explicit_targets.push(take_opt_val(args, &mut i, arg)?),
                _ if arg.starts_with("--context=") || arg.starts_with("--after-context=") || arg.starts_with("--before-context=") => {
                    let n = parse_usize_opt(args, &mut i, "--context")?;
                    context_lines = Some(context_lines.unwrap_or(0).max(n));
                }
                _ if arg.starts_with("--max-tokens=") => max_tokens = Some(parse_usize_opt(args, &mut i, "--max-tokens")?),
                _ if arg.starts_with("--symbol=") => symbol = Some(take_opt_val(args, &mut i, "--symbol")?),
                _ if arg.starts_with("--search=") || arg.starts_with("--regexp=") || arg.starts_with("--pattern=") => {
                    search_pat = Some(take_opt_val(args, &mut i, "--search")?);
                }
                _ if arg.starts_with("--file=") || arg.starts_with("--files=") || arg.starts_with("--path=") => explicit_targets.push(take_opt_val(args, &mut i, "--file")?),
                _ if search_pat.is_none() && positionals.is_empty() && looks_like_leading_dash_pattern(arg) => positionals.push(arg.to_string()),
                _ => return Err(CliParseError::Message(format!(
                    "unknown option '{arg}' for 'search' (Use '--' before patterns starting with '-', e.g. `aice search -- '{arg}'` or `-e '{arg}'`)"
                ))),
            }
        } else {
            positionals.push(arg.to_string());
        }
        i += 1;
    }

    let (mut pattern, mut targets) = if let Some(pat) = search_pat {
        (pat, positionals)
    } else if !positionals.is_empty() {
        let pat = positionals.remove(0);
        (pat, positionals)
    } else if let Some(sym) = &symbol {
        (sym.clone(), Vec::new())
    } else {
        return Err(CliParseError::Message("search requires <pattern>".to_string()));
    };
    explicit_targets.append(&mut targets);
    if pattern.is_empty() {
        return Err(CliParseError::Message("search pattern cannot be empty".to_string()));
    }
    if fixed_strings {
        pattern = format!("/{}/{}", escape_regex_literal(&pattern), if ignore_case { "i" } else { "" });
    } else if ignore_case {
        if let Some(end) = slash_regex_close(&pattern) {
            if !pattern[end + 1..].contains('i') {
                pattern.push('i');
            }
        } else {
            pattern = format!("/{}/i", pattern.replace('/', "\\/"));
        }
    }

    Ok(SearchOp {
        pattern, targets: explicit_targets, target_paths: Vec::new(), context_lines,
        line_numbers, symbol, files_with_matches, full, max_tokens, json, stats,
    })
}

fn slash_regex_close(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'/' { return None; }
    let (mut i, mut in_class, mut escaped) = (1usize, false, false);
    while i < bytes.len() {
        let b = bytes[i];
        if escaped { escaped = false; }
        else if b == b'\\' { escaped = true; }
        else if b == b'[' && !in_class { in_class = true; }
        else if b == b']' && in_class { in_class = false; }
        else if b == b'/' && !in_class {
            return raw[i + 1..].chars().all(|c| matches!(c, 'i' | 'm' | 's' | 'x' | 'u' | 'g')).then_some(i);
        }
        i += 1;
    }
    None
}
fn looks_like_path_target(raw: &str, cwd: &Path) -> bool {
    !raw.trim().is_empty()
        && (matches!(raw, "." | "..") || raw.starts_with("./") || raw.starts_with("../")
            || raw.starts_with('/') || raw.contains(['/', '\\']) || cwd.join(raw).exists())
}
fn has_glob_magic(s: &str) -> bool { s.contains(['*', '?', '[']) }
fn is_subpath_glob_pattern(raw: &str, cwd: &Path) -> bool {
    has_glob_magic(raw) && !raw.contains("..") && !Path::new(raw).is_absolute() && !cwd.join(raw).exists()
}

fn existing_glob_prefix(raw: &str, cwd: &Path) -> Option<String> {
    let norm = raw.replace('\\', "/");
    let parts: Vec<&str> = norm.split('/').take_while(|s| !has_glob_magic(s)).collect();
    if parts.is_empty() {
        return Some(".".to_string());
    }
    let candidate = parts.join("/");
    cwd.join(&candidate).is_dir().then_some(candidate)
}

fn parse_find_type(v: &str) -> Result<bool, CliParseError> {
    match v.trim() {
        "d" | "dir" | "dirs" | "directory" | "directories" => Ok(true),
        "f" | "file" | "files" => Ok(false),
        other => Err(CliParseError::Message(format!("unsupported -type/--kind '{other}' for 'find' (expected: f, d)"))),
    }
}
pub fn parse_find_args(args: &[String], cwd: &Path) -> Result<FindOp, CliParseError> {
    let (mut positionals, mut explicit_targets) = (Vec::new(), Vec::new());
    let (mut depth, mut dirs_only, mut search, mut opt_pattern, mut full) = (None, false, None, None, false);
    let (mut max_tokens, mut json, mut i, mut past_dd) = (None, false, 0, false);
    let mut exts: Vec<String> = Vec::new();

    while i < args.len() {
        let arg = args[i].as_str();
        if !past_dd && arg == "--" {
            past_dd = true;
        } else if !past_dd && arg.starts_with('-') {
            match arg {
                "--full" => full = true,
                "--json" => json = true,
                "-d" | "--depth" | "-L" | "-maxdepth" | "--maxdepth" => {
                    depth = Some(parse_usize_opt(args, &mut i, "-d/--depth")?);
                }
                "--max-tokens" => max_tokens = Some(parse_usize_opt(args, &mut i, "--max-tokens")?),
                "--search" => search = Some(take_opt_val(args, &mut i, "--search")?),
                "-p" | "--pattern" | "-name" | "--name" | "--glob" => {
                    opt_pattern = Some(take_opt_val(args, &mut i, "-p/--pattern")?);
                }
                "-e" | "--ext" | "--extension" => {
                    let raw = take_opt_val(args, &mut i, arg)?;
                    exts.extend(raw.split(',').map(|s| s.trim().trim_start_matches('.').to_string()).filter(|s| !s.is_empty()));
                }
                "-type" | "--type" | "--kind" => dirs_only = parse_find_type(&take_opt_val(args, &mut i, arg)?)?,
                "--path" => explicit_targets.push(take_opt_val(args, &mut i, "--path")?),
                _ if arg.starts_with("--type=") || arg.starts_with("--kind=") => {
                    dirs_only = parse_find_type(&take_opt_val(args, &mut i, "--type")?)?;
                }
                _ if arg.starts_with("--path=") => explicit_targets.push(take_opt_val(args, &mut i, "--path")?),
                _ if arg.starts_with("--depth=") || arg.starts_with("--maxdepth=") => {
                    depth = Some(parse_usize_opt(args, &mut i, "--depth")?);
                }
                _ if arg.starts_with("--max-tokens=") => max_tokens = Some(parse_usize_opt(args, &mut i, "--max-tokens")?),
                _ if arg.starts_with("--search=") => search = Some(take_opt_val(args, &mut i, "--search")?),
                _ if arg.starts_with("--pattern=") || arg.starts_with("--name=") || arg.starts_with("--glob=") => {
                    opt_pattern = Some(take_opt_val(args, &mut i, "--pattern")?);
                }
                _ if arg.starts_with("--ext=") || arg.starts_with("--extension=") => {
                    let raw = take_opt_val(args, &mut i, "--ext")?;
                    exts.extend(raw.split(',').map(|s| s.trim().trim_start_matches('.').to_string()).filter(|s| !s.is_empty()));
                }
                _ => return Err(CliParseError::Message(format!("unknown option '{arg}' for 'find'"))),
            }
        } else {
            positionals.push(arg.to_string());
        }
        i += 1;
    }
    if opt_pattern.is_none() && !exts.is_empty() {
        opt_pattern = Some(if exts.len() == 1 {
            format!("*.{}", exts[0])
        } else {
            let escaped: Vec<String> = exts.iter().map(|e| escape_regex_literal(e)).collect();
            format!("/\\.({})$/i", escaped.join("|"))
        });
    }

    let (pattern, targets) = if let Some(pat) = opt_pattern {
        explicit_targets.extend(positionals);
        if explicit_targets.is_empty()
            && has_glob_magic(&pat)
            && !pat.contains("..")
            && !Path::new(&pat).is_absolute()
            && !cwd.join(&pat).exists()
            && let Some(prefix) = existing_glob_prefix(&pat, cwd)
            && prefix != "."
        {
            explicit_targets.push(prefix);
        }
        (Some(pat), explicit_targets)
    } else if !explicit_targets.is_empty() {
        let pat = if positionals.len() == 1
            && search.is_none()
            && (!looks_like_path_target(&positionals[0], cwd) || is_subpath_glob_pattern(&positionals[0], cwd))
        {
            Some(positionals.remove(0))
        } else {
            explicit_targets.extend(positionals);
            None
        };
        (pat, explicit_targets)
    } else if search.is_some() || positionals.is_empty() {
        (None, positionals)
    } else if positionals.len() >= 2
        && looks_like_path_target(&positionals[0], cwd)
        && (!looks_like_path_target(&positionals[1], cwd)
            || is_subpath_glob_pattern(&positionals[1], cwd))
    {
        let pat = positionals.remove(1);
        (Some(pat), positionals)
    } else if positionals.len() == 1
        && has_glob_magic(&positionals[0])
        && !positionals[0].contains("..")
        && !Path::new(&positionals[0]).is_absolute()
        && !cwd.join(&positionals[0]).exists()
    {
        let raw = positionals.remove(0);
        if let Some(prefix) = existing_glob_prefix(&raw, cwd)
            && prefix != "."
        {
            positionals.push(prefix);
        }
        (Some(raw), positionals)
    } else if looks_like_path_target(&positionals[0], cwd) {
        (None, positionals)
    } else {
        let pat = positionals.remove(0);
        (Some(pat), positionals)
    };

    Ok(FindOp { pattern: pattern.filter(|p| !p.is_empty()), targets, target_paths: Vec::new(), depth, dirs_only, search, full, max_tokens, json })
}
pub(crate) fn run_search(op: SearchOp, cwd: &Path) -> i32 {
    match authorize(PipelineRequest::new(op, cwd.to_path_buf(), OutputSurface::Cli)) {
        Ok(gov) => match DefaultPipelineExecutor.execute_search(gov) {
            Ok(res) => StdoutWriter::emit(meter_and_seal(res)),
            Err(e) => fail_discover(cwd, "<directory>", &e.to_string(), false),
        },
        Err(e) => fail_discover(cwd, "<directory>", &e.to_string(), matches!(e, GovernanceError::Disabled)),
    }
}
pub(crate) fn run_find(op: FindOp, cwd: &Path) -> i32 {
    match authorize(PipelineRequest::new(op, cwd.to_path_buf(), OutputSurface::Cli)) {
        Ok(gov) => match DefaultPipelineExecutor.execute_find(gov) {
            Ok(res) => StdoutWriter::emit(meter_and_seal(res)),
            Err(e) => fail_discover(cwd, "<workspace-files>", &e.to_string(), false),
        },
        Err(e) => fail_discover(cwd, "<workspace-files>", &e.to_string(), matches!(e, GovernanceError::Disabled)),
    }
}
fn fail_discover(cwd: &Path, label: &str, msg: &str, is_disabled: bool) -> i32 {
    eprintln!("{msg}");
    record_failure_for_cli(cwd, TelemetryOpKind::Context, OutputSurface::Cli, label, msg, None, is_disabled);
    1
}
