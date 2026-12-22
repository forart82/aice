use std::cmp::Ordering;

use crate::time_hash::sha256_hex;

pub(crate) fn classify_friction_cause_ext(error_text: &str) -> &'static str {
    let lower = error_text.to_ascii_lowercase();
    if lower.contains("half-open")
        || (lower.contains("delimiter") && !lower.contains("unexpected closing") && !lower.contains("unclosed delimiter"))
        || (lower.contains("ambiguous") && lower.contains("boundary"))
    {
        "Line-range delimiter / boundary rejection"
    } else if lower.contains("pre-write syntax") || lower.contains("unbalanced braces") {
        "Pre-write syntax validation rejection"
    } else if lower.contains("escapes workspace root") || lower.contains("outside allowed project roots") {
        "Access denied: path escapes workspace"
    } else if lower.contains("method not found") && lower.contains("server/discover") {
        "MCP client capability probe"
    } else if lower.contains("did not match target scope") || lower.contains("search block did not match") || lower.contains("search block not found") {
        "Hunk search block mismatch"
    } else if lower.contains("malformed hunk") || lower.contains("missing closing '>>>'") || lower.contains("without matching '==='") {
        "Malformed hunk delimiter / terminator"
    } else if lower.contains("empty or malformed splice block") || (lower.contains("malformed") && lower.contains("header")) {
        "Malformed splice stream header / block"
    } else if lower.contains("symbol") && lower.contains("not found") {
        "Symbol not found (or header hijack)"
    } else if lower.contains("unsupported target") || lower.contains("unsupported language") {
        "Unsupported file extension"
    } else if lower.contains("unknown option") || lower.contains("unknown command") {
        "CLI unknown option / subcommand"
    } else if lower.contains("already exists") && lower.contains("lines") {
        "Pre-existing file overwrite guard"
    } else if lower.contains("file not found") || lower.contains("path not found") || lower.contains("target path does not exist") || lower.contains("no such file") || lower.contains("failed reading") || lower.contains("failed to stat") {
        "File read / path not found"
    } else if lower.contains("verify command exited") || lower.contains("exited non-zero") {
        "Verify command failure"
    } else if lower.contains("json") || lower.contains("yaml") {
        "Dialect hunk / JSON-YAML parse error"
    } else if lower.contains("syntax") || lower.contains("indentation") || lower.contains("unterminated") || lower.contains("unclosed delimiter") || lower.contains("unexpected closing delimiter") {
        "Syntax / indentation validation error"
    } else if lower.contains("invalid line range") {
        "Invalid line range"
    } else if lower.contains("partial ") && lower.contains("written") {
        "Partial batch-splice failure"
    } else {
        "AICE execution / tool error"
    }
}

pub fn normalize_error_text(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(rest) = text.strip_prefix("❌ Error splicing ")
        && let Some((_, after)) = rest.split_once(":\n")
    {
        text = after.trim();
    } else if let Some(rest) = text.strip_prefix("Error splicing ")
        && let Some((_, after)) = rest.split_once(':')
    {
        text = after.trim();
    }
    if text.starts_with("PARTIAL ") {
        if let Some(err_line) = text.lines().find(|l| l.trim_start().starts_with("ERR ")) {
            text = err_line.trim();
        } else if let Some(first) = text.lines().next() {
            text = first.trim();
        }
    }

    let mut core = String::with_capacity(text.len().min(320));
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("Context around ")
            || t.starts_with("Hunk payload around ")
            || t.starts_with("Did you mean:")
            || t.starts_with("File:")
            || t.starts_with("Expected:")
            || t.contains("│")
        {
            break;
        }
        if !core.is_empty() {
            core.push(' ');
        }
        core.push_str(t);
        if core.len() >= 360 {
            break;
        }
    }
    if core.is_empty() {
        core = text.lines().next().unwrap_or(text).trim().to_string();
    }

    if let Some(rest) = core.strip_prefix("ERR ")
        && let Some((loc, msg)) = rest.split_once(" - ")
    {
        let loc_trim = loc.trim();
        if loc_trim.contains(':') || looks_like_path(loc_trim) {
            core = format!("ERR <path>:<loc> - {}", msg.trim());
        }
    }

    let stripped_quotes = replace_quoted_tokens(&core);
    let stripped_paths = replace_paths_and_locs(&stripped_quotes);
    let collapsed = collapse_ws_and_nums(&stripped_paths);
    collapsed.chars().take(240).collect()
}

fn replace_quoted_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if (ch == '\'' || ch == '"') && i + 1 < chars.len() {
            let start = i + 1;
            let mut j = start;
            while j < chars.len() && chars[j] != ch && j - start <= 80 {
                j += 1;
            }
            if j < chars.len() && chars[j] == ch {
                let inner: String = chars[start..j].iter().collect();
                if matches!(inner.as_str(), ">>>" | "<<<" | "===") {
                    out.push(ch);
                    out.push_str(&inner);
                    out.push(ch);
                } else {
                    out.push_str("<q>");
                }
                i = j + 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn replace_paths_and_locs(input: &str) -> String {
    let mut out_tokens = Vec::new();
    for raw_tok in input.split_whitespace() {
        let tok = raw_tok.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';' | '.'));
        let lower = tok.to_ascii_lowercase();
        let replacement = if tok == "<q>" {
            "<q>".to_string()
        } else if looks_like_line_range(tok) {
            "<loc>".to_string()
        } else if looks_like_path(tok) {
            "<path>".to_string()
        } else if lower.starts_with("±") && lower[2..].chars().all(|c| c.is_ascii_digit()) {
            "<±n>".to_string()
        } else if tok.ends_with('t') && tok.len() > 1 && tok[..tok.len() - 1].trim_start_matches(['-', '+']).chars().all(|c| c.is_ascii_digit()) {
            "<tok>".to_string()
        } else {
            lower
        };
        out_tokens.push(replacement);
    }
    out_tokens.join(" ")
}

fn looks_like_line_range(tok: &str) -> bool {
    let t = tok.trim_matches(|c: char| matches!(c, ':' | '[' | ']'));
    if let Some(rest) = t.strip_prefix('L') {
        return rest.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b'L' || b == b':')
            && rest.bytes().any(|b| b.is_ascii_digit());
    }
    let b = t.as_bytes();
    let Some(colon) = b.iter().position(|&c| c == b':') else { return false };
    colon > 0
        && b[..colon].iter().all(u8::is_ascii_digit)
        && b[colon + 1..].iter().all(u8::is_ascii_digit)
}

fn looks_like_path(tok: &str) -> bool {
    if (tok.starts_with('<') && tok.ends_with('>'))
        || tok.starts_with("http://") || tok.starts_with("https://")
        || matches!(tok, "<<<" | ">>>" | "===")
    {
        return false;
    }
    let has_sep = tok.contains('/') || tok.contains('\\');
    let has_drive = tok.len() >= 3 && tok.as_bytes()[0].is_ascii_alphabetic() && tok.as_bytes()[1] == b':';
    if (has_sep && !matches!(tok, "l/r" | "read/write" | "yes/no" | "cli/mcp" | "json/yaml" | "a/b")) || has_drive {
        return !tok.starts_with("--") && !tok.ends_with("...");
    }
    if let Some((base, ext)) = tok.split(':').next().unwrap_or(tok).rsplit_once('.')
        && !base.is_empty() && !ext.is_empty() && ext.len() <= 6
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        && base.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && !base.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    false
}

fn collapse_ws_and_nums(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_num = false;
    for ch in input.chars() {
        if ch.is_ascii_digit() {
            if !in_num { out.push_str("<n>"); in_num = true; }
            continue;
        }
        in_num = false;
        if ch.is_whitespace() {
            if !out.ends_with(' ') { out.push(' '); }
        } else { out.push(ch); }
    }
    out.trim().to_string()
}

pub fn category_slug(cat: &str) -> String {
    let mut out = String::with_capacity(cat.len().min(32));
    let mut prev_us = false;
    for ch in cat.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us && !out.is_empty() {
            out.push('_');
            prev_us = true;
        }
        if out.len() >= 32 {
            break;
        }
    }
    out.trim_matches('_').to_string()
}

pub fn fingerprint_error(operation: &str, error_message: &str) -> (String, String, String) {
    let category = classify_friction_cause_ext(error_message);
    let op = operation.trim().to_ascii_lowercase();
    let hash_input = if category == "AICE execution / tool error" {
        let norm = normalize_error_text(error_message);
        format!("err|{op}|{category}|{norm}")
    } else {
        // Collapse well-known classified families so identical-titled clusters do not fragment.
        format!("err|{op}|{category}")
    };
    let digest = sha256_hex(hash_input.as_bytes());
    let fp = format!("err:{op}:{}:{}", category_slug(category), &digest[..12]);
    let title = format_clean_error_title(category, &op, error_message);
    (fp, category.to_string(), title)
}

fn format_clean_error_title(category: &str, op: &str, raw: &str) -> String {
    if category == "AICE execution / tool error" {
        let lines: Vec<&str> = raw.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let best = lines.iter().copied().find(|l| l.starts_with("ERR "))
            .or_else(|| lines.iter().copied().find(|l| !l.starts_with("Context around") && !l.starts_with("❌ Error splicing ") && !l.starts_with("Error splicing ") && !l.starts_with("PARTIAL ")))
            .or_else(|| lines.first().copied())
            .unwrap_or("Tool error");
        let cleaned = if let Some(rest) = best.strip_prefix("ERR ")
            && let Some((loc, msg)) = rest.split_once(" - ")
            && (loc.contains(':') || looks_like_path(loc.trim()))
        {
            format!("ERR {}", msg.trim())
        } else {
            best.to_string()
        };
        let clipped: String = cleaned.chars().take(72).collect();
        return format!("{op}: {clipped}");
    }
    format!("{category} ({op})")
}

pub fn problem_id_from_fingerprint(fp: &str) -> String {
    if let Some(rest) = fp.strip_prefix("manual:") {
        let d = sha256_hex(rest.as_bytes());
        return format!("m_{}", &d[..16]);
    }
    let d = sha256_hex(fp.as_bytes());
    format!("p_{}", &d[..16])
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let s = raw.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn compare_semver(a: &str, b: &str) -> Option<Ordering> {
    Some(parse_semver(a)?.cmp(&parse_semver(b)?))
}
