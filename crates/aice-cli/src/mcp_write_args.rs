//! Argument validation, safe alias guards (`patch`/`ops`), and heredoc-in-`diff`
//! adoption shared between `mcp_map_write` and `mcp_roots`.
use std::collections::BTreeMap;

use aice_governance::JsonValue;
use aice_governance::heredoc_targets::{is_hunk_fence_line, starts_with_heredoc_header_for};

use crate::cmd_write_quotes::{normalize_quoted_heredoc_headers, unquote_target_spec};
use crate::mcp_args::{RpcErr, opt_str};

pub(crate) const KNOWN_WRITE_KEYS: &[&str] =
    &["code", "delete", "diff", "dryRun", "filePath", "ops", "patch", "symbol"];
pub(crate) const SPLICE_VALID_KEYS: &str = "code, filePath, symbol, delete, dryRun, diff";
const DIFF_TYPE_ERR: &str =
    "Expected boolean for 'diff' (return unified diff). Hint: pass === file === / <<< === >>> hunks in 'code'.";

pub(crate) fn suggest_splice_key_hint(k: &str) -> Option<&'static str> {
    match k {
        "f" | "file" | "path" | "filepath" | "file_path" | "target" => {
            Some("use 'filePath' (or batch via 'code' with === file === headers)")
        }
        "paths" | "files" | "edits" | "batch" | "changes" => {
            Some("use 'code' with === file === headers to batch 2-4 files")
        }
        "ops" | "hunks" | "stream" | "payload" | "script" => {
            Some("use 'code' (for === file === / <<< === >>> hunks)")
        }
        "content" | "body" | "source" | "text" | "patch" | "newCode" | "new_code"
        | "newAiceCode" | "replacement" => Some("use 'code'"),
        "sym" | "fn" | "func" | "function" | "selector" => Some("use 'symbol'"),
        "dry_run" | "check" | "preview" => Some("use 'dryRun'"),
        "overwrite" | "create" | "append" | "eof" => {
            Some("use 'code' with '=== file:overwrite ===' or ':eof' header")
        }
        "remove" | "rm" => Some("use 'delete'"),
        "ServerName" | "ToolName" | "Arguments" => {
            Some("Pass arguments directly at top level, e.g. {\"code\":\"=path\\n...\"} or {\"filePath\":\"path\",\"code\":\"...\"} — do NOT wrap in ServerName/ToolName/Arguments.")
        }
        _ => None,
    }
}

pub(crate) fn has_hunk_block(payload: &str) -> bool {
    let mut stage = 0u8;
    for raw in payload.split('\n') {
        let t = raw.strip_suffix('\r').unwrap_or(raw).trim();
        match stage {
            0 if is_hunk_fence_line(t, b'<') => stage = 1,
            1 if is_hunk_fence_line(t, b'=') => stage = 2,
            2 if is_hunk_fence_line(t, b'>') => return true,
            _ => {}
        }
    }
    false
}

pub(crate) fn is_heredoc_or_hunk_payload(raw: &str) -> bool {
    let normalized = normalize_quoted_heredoc_headers(raw);
    starts_with_heredoc_header_for(&normalized, None) || has_hunk_block(&normalized)
}

pub(crate) fn push_heredoc_headers(s: &str, out: &mut Vec<String>) {
    if !s.contains("===") {
        return;
    }
    for line in s.lines() {
        let t = line.trim();
        if t.starts_with("===") && t.len() > 6 && !t.bytes().all(|b| b == b'=') {
            let inner = t.trim_matches('=').trim();
            if !inner.is_empty() && !inner.starts_with([':', '#']) {
                let target = unquote_target_spec(inner);
                let trimmed = target.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
            }
        }
    }
}

pub(crate) fn check_code_alias_conflicts(args: &BTreeMap<String, JsonValue>) -> Result<(), RpcErr> {
    for (a, b) in [("code", "patch"), ("code", "ops"), ("patch", "ops")] {
        if args.contains_key(a) && args.contains_key(b) {
            return Err((
                -32602,
                format!(
                    "Conflicting arguments for aice_splice: cannot combine '{a}' and '{b}' — use 'code'"
                ),
            ));
        }
    }
    Ok(())
}

pub(crate) fn delete_is_active(args: &BTreeMap<String, JsonValue>) -> bool {
    !matches!(args.get("delete"), None | Some(JsonValue::Bool(false)) | Some(JsonValue::Null))
}

pub(crate) fn has_explicit_code_key(args: &BTreeMap<String, JsonValue>) -> bool {
    args.contains_key("code") || args.contains_key("patch") || args.contains_key("ops")
}

/// Resolves `(code, diff)` supporting safe `patch`/`ops` aliases and heredoc-in-`diff`
/// adoption (strictly when `code`/`patch`/`ops` are absent and `delete` is false/absent).
pub(crate) fn parse_code_and_diff(
    args: &BTreeMap<String, JsonValue>,
    dry_run: bool,
) -> Result<(Option<String>, bool), RpcErr> {
    check_code_alias_conflicts(args)?;
    let mut code = opt_str(args, &["code", "patch", "ops"])?
        .map(|c| normalize_quoted_heredoc_headers(&c));
    let diff = match args.get("diff") {
        None | Some(JsonValue::Null) => dry_run,
        Some(JsonValue::Bool(b)) => *b,
        Some(JsonValue::String(s))
            if !has_explicit_code_key(args)
                && !delete_is_active(args)
                && is_heredoc_or_hunk_payload(s) =>
        {
            code = Some(normalize_quoted_heredoc_headers(s));
            false
        }
        _ => return Err((-32602, DIFF_TYPE_ERR.into())),
    };
    Ok((code, diff))
}
