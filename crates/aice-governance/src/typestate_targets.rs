use std::path::{Path, PathBuf};

use crate::heredoc_targets::{has_binary_write_payload, has_non_drive_colon_slash_str};
use crate::ops::{OperationKind, OperationTargets};
use crate::path_guard::{AuthorizedPath, is_blocked_system_path, is_path_contained};
use crate::target_spec::{has_regex_selector_part, split_target_selector_in_dir};
use crate::typestate::GovernanceError;

pub(crate) fn has_traversal_after_selector_delim_in_dir(raw: &str, cwd: &Path) -> bool {
    let b = raw.as_bytes();
    let off = if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
        && (b.len() == 2 || b[2] == b'\\' || (b[2] == b'/' && b[0].is_ascii_uppercase())) { 2 } else { 0 };
    let exact = resolve_from_cwd(Path::new(raw), cwd);
    let exact_ok = exact.exists() && !raw.split(['/', '\\']).any(|seg| seg == "..");
    !exact_ok
        && raw[off..].find([':', '#']).is_some_and(|pos| {
            off + pos > 0
                && raw[off + pos + 1..].contains("..")
                && split_target_selector_in_dir(raw, cwd).1.is_none()
        })
}

pub(crate) fn resolve_from_cwd(p: &Path, cwd: &Path) -> PathBuf {
    if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) }
}

pub(crate) fn probe_write_inline_payloads(
    op: &dyn OperationTargets,
    authorized_paths: &[AuthorizedPath],
) -> Result<(), GovernanceError> {
    if has_binary_write_payload(&op.inline_payloads(), &op.json_manifest_payloads()) {
        let fallback = authorized_paths.first().map(|p| p.canonical.clone()).unwrap_or_default();
        return Err(GovernanceError::BinaryWriteForbidden(fallback));
    }
    Ok(())
}

pub(crate) fn validate_raw_target(
    raw: &str,
    cwd: &Path,
    root: &Path,
    allowed: &[PathBuf],
    op_kind: OperationKind,
) -> Result<(), GovernanceError> {
    if raw.is_empty() {
        return Err(GovernanceError::PathOutsideAllowedRoots(PathBuf::new()));
    }
    let abs_raw = resolve_from_cwd(Path::new(raw), cwd);
    if raw.contains('\0') || has_traversal_after_selector_delim_in_dir(raw, cwd) {
        return Err(GovernanceError::PathOutsideAllowedRoots(abs_raw));
    }
    let split = split_target_selector_in_dir(raw, cwd);
    let is_regex = matches!(split, (_, Some(sel)) if has_regex_selector_part(sel));
    if has_non_drive_colon_slash_str(raw) {
        if op_kind != OperationKind::Find && is_regex {
            let abs_file = resolve_from_cwd(Path::new(split.0), cwd);
            let sel_blocked = split.1.is_some_and(regex_sel_targets_blocked_system_path);
            let raw_ok = abs_raw.exists() && is_path_contained(&abs_raw, root, allowed);
            let file_ok = !sel_blocked
                && is_path_contained(&abs_file, root, allowed)
                && (op_kind != OperationKind::Write || abs_file.exists());
            if !raw_ok && !file_ok {
                return Err(GovernanceError::PathOutsideAllowedRoots(abs_raw));
            }
        } else if !abs_raw.exists() || !is_path_contained(&abs_raw, root, allowed) {
            if op_kind == OperationKind::Read
                && let Some(msg) = detect_malformed_regex_selector(raw, cwd, root, allowed)
            {
                return Err(GovernanceError::InvalidSelector(msg));
            }
            return Err(GovernanceError::PathOutsideAllowedRoots(abs_raw));
        }
    } else if is_regex {
        let abs_file = resolve_from_cwd(Path::new(split.0), cwd);
        let sel_blocked = split.1.is_some_and(regex_sel_targets_blocked_system_path);
        let file_ok = !sel_blocked
            && is_path_contained(&abs_file, root, allowed)
            && (op_kind != OperationKind::Write || abs_file.exists());
        if op_kind == OperationKind::Find || !file_ok {
            return Err(GovernanceError::PathOutsideAllowedRoots(abs_raw));
        }
    } else if op_kind == OperationKind::Read
        && split.1.is_none()
        && !abs_raw.exists()
        && let Some(msg) = detect_malformed_regex_selector(raw, cwd, root, allowed)
    {
        return Err(GovernanceError::InvalidSelector(msg));
    }
    if op_kind == OperationKind::Read
        && let (file_part, Some(sel_part)) = split
        && let Some(msg) = detect_chained_selector_error(file_part, sel_part)
    {
        return Err(GovernanceError::InvalidSelector(msg));
    }
    Ok(())
}

fn regex_sel_targets_blocked_system_path(sel: &str) -> bool {
    let bytes = sel.as_bytes();
    let (mut start, mut i) = (0, 0);
    let (mut in_regex, mut in_class, mut in_quote) = (false, false, None);
    let mut parts = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' { i += 2; continue; }
            if b == q { in_quote = None; }
        } else if in_regex {
            match b {
                b'\\' => { i += 2; continue; }
                b'[' if !in_class => in_class = true,
                b']' if in_class => in_class = false,
                b'/' if !in_class => in_regex = false,
                _ => {}
            }
        } else {
            match b {
                b'\'' | b'"' => in_quote = Some(b),
                b'/' if i == start => in_regex = true,
                b',' => {
                    parts.push(sel[start..i].trim());
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if let Some(tail) = sel.get(start..) {
        parts.push(tail.trim());
    }
    parts
        .into_iter()
        .any(|p| p.starts_with('/') && is_blocked_system_path(Path::new(p)))
}

fn is_line_range_token(tok: &str) -> bool {
    let s = tok.trim();
    if s.is_empty() {
        return false;
    }
    let is_num = |p: &str| {
        let d = p.trim().strip_prefix(['L', 'l']).unwrap_or(p.trim());
        !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
    };
    if let Some((a, b)) = s.split_once("..").or_else(|| s.split_once('-')) {
        return is_num(a) && is_num(b);
    }
    s.strip_prefix(['L', 'l'])
        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

fn is_reserved_sel_kw(tok: &str) -> bool {
    matches!(
        tok.trim().to_ascii_lowercase().as_str(),
        "outline" | "imports" | "files" | "full" | "raw"
    )
}

pub fn detect_chained_selector_error(file_part: &str, sel_part: &str) -> Option<String> {
    for part in sel_part.split(',') {
        let p = part.trim();
        if p.is_empty() || p.starts_with('/') {
            continue;
        }
        let bytes = p.as_bytes();
        for (idx, &b) in bytes.iter().enumerate() {
            if b != b':' {
                continue;
            }
            let prev_colon = idx > 0 && bytes[idx - 1] == b':';
            let next_colon = idx + 1 < bytes.len() && bytes[idx + 1] == b':';
            if prev_colon || next_colon {
                continue;
            }
            let lhs = p[..idx].trim();
            let rhs = p[idx + 1..].trim();
            if lhs.is_empty() || rhs.is_empty() {
                continue;
            }
            if lhs.eq_ignore_ascii_case("search") {
                return Some(format!(
                    "Invalid selector '{p}' on '{file_part}' — do not chain ':search:'; use `aice search \"{rhs}\" {file_part}` instead."
                ));
            }
            if (is_line_range_token(lhs) && is_reserved_sel_kw(rhs))
                || (is_reserved_sel_kw(lhs) && is_line_range_token(rhs))
            {
                let (kw, rng) = if is_reserved_sel_kw(rhs) { (rhs, lhs) } else { (lhs, rhs) };
                return Some(format!(
                    "Invalid chained selector '{p}' on '{file_part}' — do not combine line range and ':{kw}'; use '{file_part}:{kw}' or '{file_part}:{rng}'."
                ));
            }
            if is_line_range_token(lhs) || is_line_range_token(rhs) {
                return Some(format!(
                    "Invalid chained selector '{p}' on '{file_part}' — do not chain symbol and line range; use '{file_part}:{lhs}' or '{file_part}:{rhs}'."
                ));
            }
            if is_reserved_sel_kw(lhs) || is_reserved_sel_kw(rhs) {
                return Some(format!(
                    "Invalid chained selector '{p}' on '{file_part}' — use '{file_part}:{lhs}' or '{file_part}:{rhs}'."
                ));
            }
        }
    }
    None
}

fn detect_malformed_regex_selector(
    raw: &str,
    cwd: &Path,
    root: &Path,
    allowed: &[PathBuf],
) -> Option<String> {
    let bytes = raw.as_bytes();
    let offset = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        2
    } else {
        0
    };
    let tail = &raw[offset..];
    for (pos, ch) in tail.char_indices() {
        if !matches!(ch, ':' | '#') {
            continue;
        }
        let split_at = offset + pos;
        if split_at == 0 {
            continue;
        }
        let file_part = &raw[..split_at];
        let sel_part = &raw[split_at + 1..];
        if sel_part.is_empty() || sel_part.starts_with("/..") || sel_part.contains("/../") {
            continue;
        }
        let looks_regex = sel_part.starts_with('/') || has_regex_selector_part(sel_part);
        if !looks_regex {
            continue;
        }
        if sel_part.starts_with('/') && sel_part.contains("..") && !sel_part[1..].contains('/') {
            // Unclosed regex containing `..` without traversal slashes (e.g. `file:/foo..bar`)
        } else if sel_part.contains("..") {
            continue;
        }
        if sel_part.starts_with('/') && is_blocked_system_path(Path::new(sel_part)) {
            continue;
        }
        let abs_file = resolve_from_cwd(Path::new(file_part), cwd);
        if abs_file.is_file() && is_path_contained(&abs_file, root, allowed) {
            if sel_part.starts_with('/') && !sel_part[1..].contains('/') {
                let pat = &sel_part[1..];
                return Some(format!(
                    "Invalid regex selector '{sel_part}' for {file_part} (missing closing '/'; use '{file_part}:{sel_part}/' or `aice search \"{pat}\" {file_part}`)"
                ));
            }
            return Some(format!(
                "Invalid regex selector '{sel_part}' for {file_part} (use '{file_part}:/pattern/' or `aice search \"pattern\" {file_part}`)"
            ));
        }
    }
    None
}
