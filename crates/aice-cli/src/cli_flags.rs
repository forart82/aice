use crate::cli::CliParseError;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CmdKind {
    Read,
    Search,
    Find,
    Splice,
    Enable,
    Agents,
    Gain,
    Analyze,
    Other,
}

pub(crate) fn cmd_kind_from_name(cmd: &str) -> CmdKind {
    match cmd {
        "read" | "context" | "ctx" => CmdKind::Read,
        "search" | "grep" => CmdKind::Search,
        "find" | "tree" => CmdKind::Find,
        "splice" | "write" => CmdKind::Splice,
        "enable" => CmdKind::Enable,
        "agents" => CmdKind::Agents,
        "gain" | "gains" | "stats" | "telemetry" => CmdKind::Gain,
        "analyze" => CmdKind::Analyze,
        _ => CmdKind::Other,
    }
}

pub(crate) fn flag_takes_value(kind: CmdKind, arg: &str) -> bool {
    if arg.contains('=') {
        return false;
    }
    match kind {
        CmdKind::Read => matches!(
            arg,
            "-d" | "--depth"
                | "-L"
                | "--maxDepth"
                | "--max-depth"
                | "-C"
                | "--context"
                | "-c"
                | "--context-lines"
                | "--contextLines"
                | "--max-tokens"
                | "--maxTokens"
                | "-s"
                | "--symbol"
                | "--lines"
                | "--range"
                | "--glob"
        ),
        CmdKind::Search => matches!(
            arg,
            "-C" | "--context"
                | "-c"
                | "-A"
                | "-B"
                | "--after-context"
                | "--before-context"
                | "--context-lines"
                | "--contextLines"
                | "--max-tokens"
                | "--maxTokens"
                | "-s"
                | "--symbol"
                | "--search"
                | "-e"
                | "--regexp"
                | "-p"
                | "--pattern"
                | "-f"
                | "--file"
        ),
        CmdKind::Find => matches!(
            arg,
            "-d" | "--depth"
                | "-L"
                | "-maxdepth"
                | "--maxdepth"
                | "--maxDepth"
                | "--max-depth"
                | "--max-tokens"
                | "--maxTokens"
                | "--search"
                | "-p"
                | "--pattern"
                | "-name"
                | "--name"
                | "--glob"
                | "-e"
                | "--ext"
                | "--extension"
                | "-type"
                | "--type"
                | "--kind"
                | "--path"
        ),
        CmdKind::Splice => matches!(
            arg,
            "-f" | "--file"
                | "-s"
                | "--symbol"
                | "-c"
                | "--code"
                | "--from"
                | "--insert-after"
                | "--insert-before"
                | "--edits"
                | "--batch"
        ),
        CmdKind::Enable => arg == "--mode",
        CmdKind::Agents => matches!(arg, "-a" | "--agent" | "--hook"),
        CmdKind::Gain => matches!(arg, "-p" | "--project"),
        CmdKind::Analyze => matches!(arg, "-p" | "--project" | "--transcripts-dir" | "--transcriptsDir"),
        CmdKind::Other => false,
    }
}

pub(crate) fn take_opt_val(
    args: &[String],
    i: &mut usize,
    flag: &str,
) -> Result<String, CliParseError> {
    if let Some((_, val)) = args[*i].split_once('=') {
        return Ok(val.to_string());
    }
    let next = args
        .get(*i + 1)
        .ok_or_else(|| CliParseError::Message(format!("missing value for {flag}")))?;
    *i += 1;
    Ok(next.clone())
}

pub(crate) fn parse_usize_opt(
    args: &[String],
    i: &mut usize,
    flag: &str,
) -> Result<usize, CliParseError> {
    let raw = take_opt_val(args, i, flag)?;
    raw.parse::<usize>()
        .map_err(|_| CliParseError::Message(format!("invalid integer '{raw}' for {flag}")))
}
