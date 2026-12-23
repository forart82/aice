use crate::budget::count_cl100k_exact;
use crate::context_frame::{
    ContextFrameData, MAX_USED_BY, MAX_USES, RelationItem, format_relation_item,
};
use crate::inline_cap_meta::shed_header_lines;

/// Hard maximum width for a single `// uses: ... | used-by: ...` header line.
pub(crate) const MAX_RELATIONS_LINE_CHARS: usize = 180;
/// Small-file raw byte threshold for tightened git subjects and barrel/small-file overhead capping.
pub(crate) const SMALL_FILE_ENRICH_BYTES: usize = 2_500;
/// Tighter commit subject width on small files (`< 2,500 B`).
pub(crate) const SMALL_FILE_GIT_SUBJECT_CHARS: usize = 24;
/// Whole-file barrel/small-file overhead ceiling over native baseline tokens (preserves `// git:`).
pub(crate) const WHOLE_FILE_MAX_OVERHEAD_TOKENS: usize = 40;
/// Maximum overhead on non-barrel verbatim whole-file reads (matches telemetry bloat threshold `50`).
const NON_BARREL_MAX_OVERHEAD_TOKENS: usize = 50;

fn fmt_items(items: &[RelationItem], take: usize, extra_overflow: usize) -> String {
    let shown: Vec<String> = items.iter().take(take).map(format_relation_item).collect();
    let overflow = items.len().saturating_sub(take) + extra_overflow;
    if overflow > 0 {
        if shown.is_empty() {
            format!("(+{overflow} more)")
        } else {
            format!("{}, (+{overflow} more)", shown.join(", "))
        }
    } else {
        shown.join(", ")
    }
}

/// Formats `// uses: ... | used-by: ...` strictly within `MAX_RELATIONS_LINE_CHARS` (180 chars)
/// by shrinking item counts greedily before falling back to compact overflow counters.
pub(crate) fn format_bounded_relations_line(data: &ContextFrameData) -> Option<String> {
    let has_u = !data.uses.is_empty();
    let has_ub = !data.used_by.is_empty();
    if !has_u && !has_ub {
        return None;
    }

    let mut u_cap = data.uses.len().min(MAX_USES);
    let mut ub_cap = data.used_by.len().min(MAX_USED_BY);

    let build = |uc: usize, ubc: usize| -> String {
        match (has_u, has_ub) {
            (true, true) => format!(
                "// uses: {} | used-by: {}",
                fmt_items(&data.uses, uc, data.uses_overflow),
                fmt_items(&data.used_by, ubc, data.used_by_overflow),
            ),
            (true, false) => format!(
                "// uses: {}",
                fmt_items(&data.uses, uc, data.uses_overflow),
            ),
            (false, true) => format!(
                "// used-by: {}",
                fmt_items(&data.used_by, ubc, data.used_by_overflow),
            ),
            (false, false) => String::new(),
        }
    };

    let mut line = build(u_cap, ub_cap);
    while line.chars().count() > MAX_RELATIONS_LINE_CHARS {
        let u_total = data.uses.len();
        let ub_total = data.used_by.len();
        if ub_cap > 1 && (ub_cap >= u_cap || u_cap <= 1) {
            ub_cap -= 1;
        } else if u_cap > 1 {
            u_cap -= 1;
        } else if has_u && has_ub && ub_cap == 1 && ub_total > 0 && u_cap == 1 && u_total > 0 {
            let ub_has_bridge = data.used_by.first().is_some_and(|i| i.tag.is_some());
            if ub_has_bridge {
                u_cap = 0;
            } else {
                ub_cap = 0;
            }
        } else {
            break;
        }
        line = build(u_cap, ub_cap);
    }

    if line.chars().count() > MAX_RELATIONS_LINE_CHARS {
        let cut: String = line
            .chars()
            .take(MAX_RELATIONS_LINE_CHARS.saturating_sub(3))
            .collect();
        line = format!("{cut}...");
    }
    line.push('\n');
    Some(line)
}

fn is_barrel_entry_file(rel_path: &str) -> bool {
    let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
    matches!(
        base,
        "lib.rs"
            | "mod.rs"
            | "index.ts"
            | "index.tsx"
            | "index.js"
            | "index.jsx"
            | "index.mjs"
            | "__init__.py"
    )
}

fn trim_combined_relations_to_single_side(header: &str) -> Option<(String, usize)> {
    let mut changed = false;
    let mut kept_rel_tok = 0usize;
    let mut out = String::with_capacity(header.len());
    for line in header.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if trimmed.starts_with("// uses: ")
            && let Some((lhs, rhs)) = trimmed.split_once(" | used-by: ")
        {
            let kept = if rhs.len() <= lhs.len().saturating_sub(9) {
                format!("// used-by: {rhs}\n")
            } else {
                format!("{lhs}\n")
            };
            kept_rel_tok = count_cl100k_exact(&kept);
            out.push_str(&kept);
            changed = true;
            continue;
        }
        out.push_str(line);
    }
    changed.then_some((out, kept_rel_tok))
}

fn has_bridge_relation_line(header: &str) -> bool {
    header.lines().any(|l| {
        (l.starts_with("// uses:") || l.starts_with("// used-by:"))
            && l.contains('[')
            && l.contains(']')
    })
}

/// Enforces the whole-file enrichment overhead ceiling while ALWAYS preserving `// git:` (Step 32 C1):
/// - Barrel/entry files (`lib.rs`, `mod.rs`, `index.ts`, etc.) and tiny `< 900 B` non-bridge files:
///   keep overhead `<= 40` BPE tokens by shedding `// also-in:` and `// uses:`/`// used-by:`.
/// - Non-barrel files: keep overhead `<= max(50, native_tok / 20)` (or `<= max(65, native_tok / 20)`
///   when carrying cross-language framework/data bridges like `[symfony-render]`/`[twig-extends]`)
///   by shedding `// also-in:`, then shrinking combined `// uses: ... | used-by: ...` to 1 concise
///   side (<= 14t), then shedding relations completely if overhead still exceeds ceiling.
pub(crate) fn enforce_whole_file_header_ceiling(
    mut header: String,
    rel_path: &str,
    body: &str,
    raw_src: &str,
    enforce: bool,
) -> String {
    if !enforce || raw_src.is_empty() {
        return header;
    }
    let native_tok = count_cl100k_exact(raw_src);
    let body_tok = count_cl100k_exact(body);
    let overhead =
        |hdr: &str| count_cl100k_exact(hdr).saturating_add(body_tok).saturating_sub(native_tok);

    let is_barrel = is_barrel_entry_file(rel_path);
    let has_bridge = !is_barrel && has_bridge_relation_line(&header);
    let strict_small = is_barrel || (raw_src.len() < 900 && !has_bridge);
    let ceiling = if strict_small {
        WHOLE_FILE_MAX_OVERHEAD_TOKENS
    } else if has_bridge {
        65usize.max(native_tok / 20)
    } else {
        NON_BARREL_MAX_OVERHEAD_TOKENS.max(native_tok / 20)
    };
    let small_barrel =
        is_barrel && raw_src.len() < SMALL_FILE_ENRICH_BYTES && body_tok >= native_tok;
    if overhead(&header) <= ceiling && !small_barrel {
        return header;
    }

    // Step 1: Shed `// also-in:` first.
    if overhead(&header) > ceiling || small_barrel {
        header = shed_header_lines(&header, |l| l.starts_with("// also-in"));
    }
    if overhead(&header) <= ceiling && !small_barrel {
        return header;
    }

    // Step 2: On non-barrel files, keep a single concise relation side (<= 14t) before shedding
    // all relations (preserves Step 28 whole-file relation negative gate without bloating router.rs).
    if !small_barrel
        && let Some((slimmed, rel_tok)) = trim_combined_relations_to_single_side(&header)
        && (overhead(&slimmed) <= ceiling || (rel_tok <= 14 && overhead(&slimmed) <= ceiling + 5))
    {
        return slimmed;
    }

    // Step 3: Shed `// uses:` / `// used-by:` when total overhead still exceeds ceiling (or small barrel).
    // Note: `// git:` is intentionally preserved to satisfy Step 32 C1 (`2-commit` code control).
    header = shed_header_lines(&header, |l| {
        l.starts_with("// uses:") || l.starts_with("// used-by:")
    });
    if strict_small && overhead(&header) > ceiling {
        header = compact_small_git_churn_suffix(&header);
    }
    header
}

fn compact_small_git_churn_suffix(header: &str) -> String {
    let mut out = String::with_capacity(header.len());
    for line in header.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if trimmed.starts_with("// git: ")
            && let Some(pos) = trimmed.rfind(" (churn: ")
            && trimmed.ends_with(')')
        {
            out.push_str(&trimmed[..pos]);
            out.push('\n');
            continue;
        }
        out.push_str(line);
    }
    out
}
