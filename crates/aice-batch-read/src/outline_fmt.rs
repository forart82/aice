use aice_lang_registry::{LanguageId, OutlineEntry, SymbolKind};

use crate::transpile_helpers::js_ts_const_tag;

const MAX_SIG_CHARS: usize = 72;
const MAX_PACKED_ITEMS_PER_LINE: usize = 8;
const MAX_PACKED_LINE_CHARS: usize = 96;

fn is_packable_short_entry(e: &OutlineEntry) -> bool {
    e.end_line <= e.start_line.saturating_add(1)
        && matches!(e.kind, SymbolKind::Constant | SymbolKind::Function | SymbolKind::Method)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

fn strip_depth0_body(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let (mut paren, mut bracket, mut angle) = (0usize, 0usize, 0usize);
    let (mut in_sq, mut in_dq, mut in_bt, mut esc) = (false, false, false, false);
    for (i, &b) in bytes.iter().enumerate() {
        if esc { esc = false; continue; }
        if (in_sq || in_dq || in_bt) && b == b'\\' { esc = true; continue; }
        if !in_dq && !in_bt && b == b'\'' { in_sq = !in_sq; continue; }
        if !in_sq && !in_bt && b == b'"' { in_dq = !in_dq; continue; }
        if !in_sq && !in_dq && b == b'`' { in_bt = !in_bt; continue; }
        if in_sq || in_dq || in_bt { continue; }
        match b {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'<' if paren == 0 => angle += 1,
            b'>' if paren == 0 => angle = angle.saturating_sub(1),
            b'{' if paren == 0 && bracket == 0 && angle == 0 => return raw[..i].trim_end(),
            _ => {}
        }
    }
    raw.trim_end()
}

fn strip_fn_inline_tail(sig: &str) -> &str {
    let bytes = sig.as_bytes();
    let (mut paren, mut bracket, mut saw_close) = (0usize, 0usize, false);
    let (mut in_sq, mut in_dq, mut esc) = (false, false, false);
    for (i, &b) in bytes.iter().enumerate() {
        if esc { esc = false; continue; }
        if (in_sq || in_dq) && b == b'\\' { esc = true; continue; }
        if !in_dq && b == b'\'' { in_sq = !in_sq; continue; }
        if !in_sq && b == b'"' { in_dq = !in_dq; continue; }
        if in_sq || in_dq { continue; }
        match b {
            b'(' => paren += 1,
            b')' => {
                paren = paren.saturating_sub(1);
                if paren == 0 { saw_close = true; }
            }
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'=' if saw_close && paren == 0 && bracket == 0 && bytes.get(i + 1) == Some(&b'>') => {
                return sig[..i].trim_end();
            }
            b':' if saw_close && paren == 0 && bracket == 0 => {
                let after = sig[i + 1..].trim_start();
                if after.is_empty()
                    || after.starts_with("return ")
                    || after.starts_with("pass")
                    || after.starts_with("raise ")
                    || after.starts_with("yield ")
                {
                    return sig[..i].trim_end();
                }
            }
            _ => {}
        }
    }
    sig.trim_end_matches([';', ':']).trim_end()
}

fn join_multiline_sig(e: &OutlineEntry, src_lines: &[&str]) -> Option<String> {
    if e.start_line == 0 || e.start_line > src_lines.len() {
        return None;
    }
    let first = src_lines[e.start_line - 1].trim();
    if !matches!(e.kind, SymbolKind::Function | SymbolKind::Method) {
        return None;
    }
    let open = first.find('(')?;
    let mut depth = 0i32;
    let mut out = String::new();
    let max_end = e.end_line.min(e.start_line.saturating_add(12)).min(src_lines.len());
    for (idx, &ln) in src_lines[e.start_line - 1..max_end].iter().enumerate() {
        let part = ln.trim();
        if part.starts_with(')') && out.ends_with(',') {
            out.pop();
        } else if !out.is_empty() && !out.ends_with('(') && !part.starts_with(')') {
            out.push(' ');
        }
        out.push_str(part);
        let scan = if idx == 0 { &part[open..] } else { part };
        for b in scan.bytes() {
            if b == b'(' { depth += 1; } else if b == b')' { depth -= 1; }
        }
        if depth <= 0 {
            return Some(out);
        }
    }
    Some(out)
}

pub(crate) fn compact_outline_sig(e: &OutlineEntry, src_lines: &[&str]) -> String {
    let raw_owned = e.signature.as_deref().map(str::trim).filter(|s| !s.is_empty()).and_then(|s| {
        if matches!(e.kind, SymbolKind::Function | SymbolKind::Method) && s.contains('(') && !s.contains(')') {
            join_multiline_sig(e, src_lines)
        } else {
            None
        }
    });
    let Some(raw) = raw_owned.as_deref().or_else(|| e.signature.as_deref().map(str::trim).filter(|s| !s.is_empty())) else {
        return String::new();
    };
    if raw == e.name {
        return String::new();
    }
    let stripped = strip_depth0_body(raw).trim_end_matches(';').trim();
    let short = e.name.rsplit(['.', ':']).next().unwrap_or(&e.name);
    let compact = match e.kind {
        SymbolKind::Function | SymbolKind::Method => {
            let Some(p_idx) = stripped.find('(') else {
                return String::new();
            };
            let tail = strip_fn_inline_tail(&stripped[p_idx..]).trim();
            if tail.is_empty() || tail == "()" {
                return String::new();
            }
            truncate_chars(tail, MAX_SIG_CHARS)
        }
        SymbolKind::Class
        | SymbolKind::Struct
        | SymbolKind::Interface
        | SymbolKind::Trait
        | SymbolKind::Enum
        | SymbolKind::Module => {
            let Some(pos) = stripped.find(short) else {
                return String::new();
            };
            let tail = stripped[pos + short.len()..]
                .trim()
                .trim_end_matches([':', '=', '{'])
                .trim();
            if tail.is_empty() || matches!(tail, "struct" | "interface" | "class" | "enum" | "trait") {
                return String::new();
            }
            let clean = tail.strip_prefix(':').map(str::trim).unwrap_or(tail);
            if clean.is_empty() {
                return String::new();
            }
            truncate_chars(clean, MAX_SIG_CHARS)
        }
        SymbolKind::Constant => return String::new(),
        _ => {
            let clean = stripped.trim_end_matches([':', '{']).trim();
            if clean.is_empty() || clean == e.name {
                return String::new();
            }
            truncate_chars(clean, MAX_SIG_CHARS)
        }
    };
    if compact.is_empty() {
        String::new()
    } else {
        format!(" : {compact}")
    }
}

fn outline_kind_tag(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Module => "mod",
        SymbolKind::Struct => "struct",
        SymbolKind::Class => "class",
        SymbolKind::Interface => "iface",
        SymbolKind::Trait => "trait",
        SymbolKind::Enum => "enum",
        SymbolKind::Function | SymbolKind::Method => "fn",
        SymbolKind::Constant => "const",
        SymbolKind::Table => "table",
        SymbolKind::View => "view",
        SymbolKind::Trigger => "trigger",
        SymbolKind::Procedure => "proc",
        SymbolKind::Query => "query",
        SymbolKind::Section => "sec",
        SymbolKind::Block => "block",
    }
}

fn entry_tag(e: &OutlineEntry, lang: LanguageId, src_lines: &[&str]) -> &'static str {
    if e.kind == SymbolKind::Constant {
        let line = src_lines.get(e.start_line.saturating_sub(1)).copied();
        js_ts_const_tag(lang, e.signature.as_deref(), line)
    } else {
        outline_kind_tag(e.kind)
    }
}

pub(crate) fn format_outline_entries(
    entries: &[OutlineEntry],
    lang: LanguageId,
    src: &str,
    is_auto: bool,
    out: &mut String,
) {
    let src_lines: Vec<&str> = src.lines().collect();
    let compact_pack = entries.len() > 16;
    let mut i = 0;
    while i < entries.len() {
        let e = &entries[i];
        let tag = entry_tag(e, lang, &src_lines);
        if compact_pack && is_packable_short_entry(e) {
            let mut end_idx = i + 1;
            let mut names_len = e.name.len();
            while end_idx < entries.len() && (end_idx - i) < MAX_PACKED_ITEMS_PER_LINE {
                let next = &entries[end_idx];
                let prev = &entries[end_idx - 1];
                if !is_packable_short_entry(next)
                    || next.start_line > prev.end_line.saturating_add(2)
                    || entry_tag(next, lang, &src_lines) != tag
                    || names_len + 2 + next.name.len() > MAX_PACKED_LINE_CHARS
                {
                    break;
                }
                names_len += 2 + next.name.len();
                end_idx += 1;
            }
            if end_idx - i >= 2 {
                let names: Vec<&str> = entries[i..end_idx].iter().map(|x| x.name.as_str()).collect();
                let first_line = entries[i].start_line;
                let last_line = entries[end_idx - 1].end_line;
                if first_line == last_line {
                    out.push_str(&format!("{tag} {} # [L{first_line}]\n", names.join(", ")));
                } else {
                    out.push_str(&format!("{tag} {} # [L{first_line}-L{last_line}]\n", names.join(", ")));
                }
                i = end_idx;
                continue;
            }
        }
        let sig = if compact_pack && e.end_line <= e.start_line.saturating_add(1) {
            String::new()
        } else {
            compact_outline_sig(e, &src_lines)
        };
        if is_auto && e.start_line == e.end_line {
            out.push_str(&format!("{tag} {} # [L{}]{sig}\n", e.name, e.start_line));
        } else {
            out.push_str(&format!("{tag} {} # [L{}-L{}]{sig}\n", e.name, e.start_line, e.end_line));
        }
        i += 1;
    }
}
