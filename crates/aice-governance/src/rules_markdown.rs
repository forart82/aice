use crate::config_discovery::AiceSurfaceMode;

pub use crate::rules_idioms::{
    MAX_BASE_RULES_TOKENS, MAX_PINNED_IDIOMS_COUNT, MAX_PINNED_IDIOMS_TABLE_TOKENS,
    PinnedIdiomEntry, estimate_markdown_tokens, format_pinned_idioms_section,
    mandatory_rules_for_mode_with_idioms, render_rules_with_pinned_idioms,
};

pub const MAX_AGENTS_MD_BYTES: usize = 22_000;
pub(crate) const AICE_VERSION_STR: &str = env!("CARGO_PKG_VERSION");

pub const MANDATORY_AGENT_RULES_CLI_MARKDOWN: &str = concat!(
    "<!-- AICE:START v",
    env!("CARGO_PKG_VERSION"),
    " -->\n",
    "## AICE\n",
    "- Gate: aice.config.json (do NOT read it first); aice disable/enable; aice agents hook.\n",
    "- ONLY aice (read/search/find/splice/verify); no native/cat/sed/grep/find/python3. Binary (.png/.pdf) or outside (../): use native read_file.\n",
    "- Turn-First: read all targets in parallel upfront (no re-reads); plan all edits upfront.\n",
    "- Read: 2-4 targets (`<8KB`)/call (aice read a.rs b.rs, a.rs:sym, a.rs:L1-L80, a.rs:outline, aice search <pat>, aice find); 5+: parallel `aice read` (1 aice cmd/shell; never chain && ; newlines; no output.txt).\n",
    "- Splice native code: 1 `aice splice << 'EOF'` for 2-4 files all hunks (=== a.rs === + <<<\\nold\\n===\\nnew\\n>>>, :sym/:eof/:overwrite/:sym:delete, NEVER wrap full replacements in `<<< >>>`); 5+ files: parallel batched calls; then `aice verify \"<test_cmd>\"`.\n",
    "<!-- AICE:END -->"
);

pub const MANDATORY_AGENT_RULES_MCP_MARKDOWN: &str = concat!(
    "<!-- AICE:START v",
    env!("CARGO_PKG_VERSION"),
    " -->\n",
    "## AICE\n",
    "- Gate: aice.config.json (do NOT read it first); enabled:false; aice agents hook.\n",
    "- ONLY MCP aice_read/aice_splice; no native/cat/sed/grep/find/python3. Binary (.png/.pdf) or outside (../): use native read_file.\n",
    "- Turn-First: read targets in parallel upfront (no re-reads); plan all edits upfront.\n",
    "- Read: :outline/search/symbol first (no chunked reads); 2-4 targets (`<8KB`) {paths:[\"a.rs\"]},{path:\"dir/\"},{glob:\"*.rs\"},{search:\"pat\"},lines:\"1-80\",a.rs:outline; 5+: parallel (no output.txt).\n",
    "- Splice native code: 1 `aice_splice` call for 2-4 files ({code:\"=== a.rs ===\\n<<<\\nold\\n===\\nnew\\n>>>\\n=== b.rs ===\"},{filePath,code},:sym/:eof/:sym:delete,=== a.rs:overwrite ===,NEVER wrap full replacements in `<<< >>>`); 5+ files: parallel aice_splice calls, verify.\n",
    "<!-- AICE:END -->"
);

pub const GLOBAL_GEMINI_RULES_MARKDOWN: &str = concat!(
    "<!-- AICE:START v",
    env!("CARGO_PKG_VERSION"),
    " -->\n",
    "## AICE\n",
    "- AICE MCP is globally active by default (no config); opt out via aice.config.json {\"enabled\": false}. If disabled, use native tools immediately.\n",
    "- ONLY MCP aice_read/aice_splice; no native/cat/sed/grep/find/python3. Binary/outside (../): native read_file; abs paths.\n",
    "- Turn-First: read parallel upfront (no re-reads); plan edits upfront.\n",
    "- Read: :outline/search/symbol first (no chunked full-file reads); 2-4 targets (<8KB) (paths, path:\"dir/\", glob, search, symbol, lines); 5+: parallel.\n",
    "- Splice: 1 aice_splice 2-4 files all hunks ({code:\"=== f ===\\n<<<\\nold\\n===\\nnew\\n>>>\"}, :sym/:eof/:sym:delete, === f:overwrite ===, never wrap full rewrites in <<< >>>); 5+: parallel, verify.\n",
    "- No MCP? aice read f:outline|f:L1-L80, aice search pat, aice splice << 'EOF' (1 aice/shell; never chain && ; newlines, parallel calls).\n",
    "<!-- AICE:END -->"
);

pub fn mandatory_rules_for_mode(mode: AiceSurfaceMode) -> &'static str {
    match mode {
        AiceSurfaceMode::Cli => MANDATORY_AGENT_RULES_CLI_MARKDOWN,
        AiceSurfaceMode::Mcp => MANDATORY_AGENT_RULES_MCP_MARKDOWN,
        AiceSurfaceMode::Both => MANDATORY_AGENT_RULES_MARKDOWN,
    }
}

pub const MANDATORY_AGENT_RULES_MARKDOWN: &str = concat!(
    "<!-- AICE:START v",
    env!("CARGO_PKG_VERSION"),
    " -->\n",
    "## AICE\n",
    "- Gate: aice.config.json (do NOT read it first); aice agents hook.\n",
    "- ONLY aice or MCP; no native/cat/sed/grep/find/python3. Binary (.png/.pdf) or outside (../): use native read_file.\n",
    "- Turn-First: read all targets in parallel upfront (no re-reads); plan all edits upfront.\n",
    "- Read: 2-4 targets (`<8KB`) (aice_read({paths:[\"a.rs\"]}), {path:\"dir/\"}, {glob:\"*.rs\"}, aice read a.rs:sym); 5+ targets: parallel `aice_read`/`aice read` (1 aice/shell, no && ; newlines, no output.txt).\n",
    "- Splice native code: 2-4 files all hunks (aice_splice({code:...}), {filePath,code}, 1 `aice splice << 'EOF'`); 5+ files: parallel calls; then aice verify \"<test_cmd>\". === a.rs === <<<\\nold\\n===\\nnew\\n>>>, :sym/:eof/:overwrite. NEVER wrap full replacements in `<<< >>>`.\n",
    "<!-- AICE:END -->"
);

pub const ALWAYS_ON_AICE_RULE_FILE: &str = concat!(
    "---\n",
    "trigger: always_on\n",
    "description: AICE\n",
    "---\n\n",
    "<!-- AICE:START v",
    env!("CARGO_PKG_VERSION"),
    " -->\n",
    "## AICE\n",
    "- Gate: aice.config.json (do NOT read it first); aice agents hook.\n",
    "- ONLY aice or MCP; no native/cat/sed/grep/find/python3. Binary (.png/.pdf) or outside (../): use native read_file.\n",
    "- Turn-First: read all targets in parallel upfront (no re-reads); plan all edits upfront.\n",
    "- Read: 2-4 targets (`<8KB`) (aice_read({paths:[\"a.rs\"]}), {path:\"dir/\"}, {glob:\"*.rs\"}, aice read a.rs:sym); 5+ targets: parallel `aice_read`/`aice read` (1 aice/shell, no && ; newlines, no output.txt).\n",
    "- Splice native code: 2-4 files all hunks (aice_splice({code:...}), {filePath,code}, 1 `aice splice << 'EOF'`); 5+ files: parallel calls; then aice verify \"<test_cmd>\". === a.rs === <<<\\nold\\n===\\nnew\\n>>>, :sym/:eof/:overwrite. NEVER wrap full replacements in `<<< >>>`.\n",
    "<!-- AICE:END -->\n"
);

fn parse_fence_open(line: &str) -> Option<(char, usize, &str)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    if count >= 3 { Some((ch, count, &trimmed[count..])) } else { None }
}

fn is_aice_start_line(line: &str) -> bool {
    let t = line.strip_prefix('\u{FEFF}').unwrap_or(line).trim();
    if let Some(inner) = t.strip_prefix("<!--").and_then(|s| s.strip_suffix("-->")) {
        let inner = inner.trim();
        return inner == "AICE:START" || inner.starts_with("AICE:START v");
    }
    let lower = t.to_ascii_lowercase();
    lower.starts_with("## aice") && (lower.contains("- mandatory") || lower.contains("cheat-card"))
}

fn is_aice_end_line(line: &str) -> bool {
    line.trim()
        .strip_prefix("<!--")
        .and_then(|s| s.strip_suffix("-->"))
        .is_some_and(|inner| inner.trim() == "AICE:END")
}

fn is_non_aice_top_heading(line: &str) -> bool {
    let t = line.trim_start_matches([' ', '\t']);
    let is_h12 = t.starts_with("# ") || t.starts_with("#\t") || t.starts_with("## ") || t.starts_with("##\t");
    is_h12 && !t.to_ascii_lowercase().starts_with("## aice")
}

pub(crate) fn find_all_directive_spans_outside_fences(markdown: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut active_start: Option<usize> = None;
    let mut pos = 0usize;
    let total = markdown.len();

    while pos <= total {
        let nl = markdown[pos..].find('\n').map(|o| pos + o);
        let line_end = nl.unwrap_or(total);
        let clean = markdown[pos..line_end].strip_suffix('\r').unwrap_or(&markdown[pos..line_end]);

        if let Some((ch, count, rest)) = parse_fence_open(clean) {
            match fence {
                None if ch == '~' || !rest.contains('`') => fence = Some((ch, count)),
                Some((fch, flen)) if ch == fch && count >= flen && rest.trim().is_empty() => fence = None,
                _ => {}
            }
        } else if fence.is_none() {
            if active_start.is_none() {
                if is_aice_start_line(clean) {
                    active_start = Some(pos);
                }
            } else if is_aice_end_line(clean) {
                spans.push((active_start.unwrap(), pos + clean.len()));
                active_start = None;
            } else if is_non_aice_top_heading(clean) {
                spans.push((active_start.unwrap(), pos));
                active_start = None;
            }
        }
        let Some(nl_pos) = nl else { break };
        pos = nl_pos + 1;
    }
    if let Some(start) = active_start {
        spans.push((start, total));
    }
    spans
}

pub fn strip_all_markdown_directives(markdown: &str) -> (String, bool) {
    let spans = find_all_directive_spans_outside_fences(markdown);
    if spans.is_empty() {
        return (markdown.trim().to_string(), false);
    }
    let mut segments = Vec::new();
    let mut last = 0usize;
    for (s, e) in spans {
        let seg = markdown[last..s].trim();
        if !seg.is_empty() {
            segments.push(seg);
        }
        last = e;
    }
    let tail = markdown[last..].trim();
    if !tail.is_empty() {
        segments.push(tail);
    }
    (segments.join("\n\n"), true)
}

pub(crate) fn strip_orphan_markers_outside_fences(markdown: &str) -> String {
    if !markdown.contains("AICE:START") && !markdown.contains("AICE:END") {
        return markdown.to_string();
    }
    let mut fence: Option<(char, usize)> = None;
    let mut kept = Vec::new();
    for line in markdown.lines() {
        if let Some((ch, count, rest)) = parse_fence_open(line) {
            match fence {
                None if ch == '~' || !rest.contains('`') => fence = Some((ch, count)),
                Some((fch, flen)) if ch == fch && count >= flen && rest.trim().is_empty() => fence = None,
                _ => {}
            }
            kept.push(line);
            continue;
        }
        if fence.is_none() && (is_aice_start_line(line) || is_aice_end_line(line)) {
            continue;
        }
        kept.push(line);
    }
    kept.join("\n").trim().to_string()
}

pub fn has_agents_md_include(markdown: &str) -> bool {
    let mut fence: Option<(char, usize)> = None;
    for line in markdown.lines() {
        if let Some((ch, count, rest)) = parse_fence_open(line) {
            match fence {
                None if ch == '~' || !rest.contains('`') => { fence = Some((ch, count)); continue; }
                Some((fch, flen)) if ch == fch && count >= flen && rest.trim().is_empty() => { fence = None; continue; }
                _ => {}
            }
        }
        if fence.is_some() {
            continue;
        }
        for pat in ["@AGENTS.md", "@./AGENTS.md"] {
            if let Some(idx) = line.find(pat) {
                let prev_ok = idx == 0 || matches!(line.as_bytes()[idx - 1], b' ' | b'\t' | b'(');
                let after = idx + pat.len();
                let next_ok = after == line.len()
                    || matches!(line.as_bytes()[after], b' ' | b'\t' | b')' | b'.' | b',' | b';' | b':');
                if prev_ok && next_ok {
                    return true;
                }
            }
        }
    }
    false
}

pub fn extract_version_from_markdown(text: &str) -> Option<String> {
    let (s, e) = *find_all_directive_spans_outside_fences(text).first()?;
    let slice = &text[s..e];
    if let Some(idx) = slice.find("AICE:START v") {
        let rest = &slice[idx + "AICE:START v".len()..];
        let ver: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .collect();
        if !ver.is_empty() {
            return Some(ver);
        }
    }
    if slice.contains("AICE:START") {
        return Some("legacy".to_string());
    }
    None
}
