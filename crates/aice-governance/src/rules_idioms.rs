use crate::config_discovery::AiceSurfaceMode;
use crate::rules_markdown::mandatory_rules_for_mode;

pub const MAX_BASE_RULES_TOKENS: usize = 300;
pub const MAX_PINNED_IDIOMS_TABLE_TOKENS: usize = 150;
pub const MAX_PINNED_IDIOMS_COUNT: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedIdiomEntry {
    pub signature: String,
    pub summary: String,
}

pub fn estimate_markdown_tokens(text: &str) -> usize {
    let (mut total, mut cur_kind, mut run_len) = (0usize, 0u8, 0usize);
    let flush = |total: &mut usize, kind: u8, len: usize| {
        if len > 0 {
            *total += if kind == 1 {
                len.div_ceil(5).max(1)
            } else {
                len.div_ceil(2).max(1)
            };
        }
    };
    for ch in text.chars() {
        let kind = if ch.is_whitespace() {
            0
        } else if ch.is_alphanumeric() || ch == '_' {
            1
        } else {
            2
        };
        if kind == cur_kind && kind != 0 {
            run_len += 1;
        } else {
            flush(&mut total, cur_kind, run_len);
            cur_kind = kind;
            run_len = usize::from(kind != 0);
        }
    }
    flush(&mut total, cur_kind, run_len);
    total
}

fn sanitize_idiom_cell(raw: &str, max_chars: usize) -> String {
    let mut cleaned = raw.to_string();
    while cleaned.contains("<!--") || cleaned.contains("-->") || cleaned.contains("##") {
        cleaned = cleaned
            .replace("<!--", " ")
            .replace("-->", " ")
            .replace("##", " ");
    }
    let mut out = String::new();
    let mut prev_ws = true;
    for ch in cleaned.chars() {
        let mapped = if ch.is_whitespace() || matches!(ch, '|' | '`') {
            ' '
        } else {
            ch
        };
        if mapped == ' ' {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(mapped);
            prev_ws = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    let mut trunc: String = trimmed.chars().take(keep).collect();
    trunc.push_str("...");
    trunc
}

pub fn format_pinned_idioms_section(entries: &[PinnedIdiomEntry]) -> Option<String> {
    let header = "### Pinned Idioms\n| Idiom | Expansion |\n|---|---|";
    let mut out = String::from(header);
    let mut added = 0usize;
    for entry in entries {
        if added >= MAX_PINNED_IDIOMS_COUNT {
            break;
        }
        let sig = sanitize_idiom_cell(&entry.signature, 48);
        let sum = sanitize_idiom_cell(&entry.summary, 84);
        if sig.is_empty() || sum.is_empty() {
            continue;
        }
        let row = format!("\n| `{sig}` | `{sum}` |");
        let cand = format!("{out}{row}");
        if estimate_markdown_tokens(&cand) > MAX_PINNED_IDIOMS_TABLE_TOKENS {
            break;
        }
        out = cand;
        added += 1;
    }
    (added > 0).then_some(out)
}

pub fn render_rules_with_pinned_idioms(base_rules: &str, entries: &[PinnedIdiomEntry]) -> String {
    let Some(table) = format_pinned_idioms_section(entries) else {
        return base_rules.to_string();
    };
    let trimmed = base_rules.trim_end_matches(['\r', '\n']);
    let trailing = &base_rules[trimmed.len()..];
    if let Some(prefix) = trimmed.strip_suffix("<!-- AICE:END -->") {
        let prefix = prefix.trim_end_matches(['\r', '\n']);
        format!("{prefix}\n{table}\n<!-- AICE:END -->{trailing}")
    } else {
        format!("{trimmed}\n\n{table}{trailing}")
    }
}

pub fn mandatory_rules_for_mode_with_idioms(
    mode: AiceSurfaceMode,
    entries: &[PinnedIdiomEntry],
) -> String {
    render_rules_with_pinned_idioms(mandatory_rules_for_mode(mode), entries)
}
