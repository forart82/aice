use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use aice_governance::{
    AiceSurfaceMode, BinaryProbeResult, MAX_PINNED_IDIOMS_COUNT, MAX_PINNED_IDIOMS_TABLE_TOKENS,
    PinnedIdiomEntry, RulesSyncStatus, escape_json_str, format_pinned_idioms_section,
    load_config_checked, probe_file, sync_project_workspace_rules_with_idioms,
};
use aice_idioms::{
    IdiomCandidate, IdiomTier, ScanConfig, count_bpe_tokens, format_pinned_idiom_table,
    load_project_idioms, scan_boilerplate_candidates,
};

const MAX_SCAN_DEPTH: usize = 6;
const MAX_SCAN_FILES: usize = 128;
const MAX_SCAN_FILE_BYTES: u64 = 32 * 1024;
const MAX_SCAN_TOTAL_LINES: usize = 8_000;

fn compact_template_body(template: &str) -> String {
    template
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

pub(crate) fn sync_pinned_idioms_for_enable(
    root: &Path,
    mode: AiceSurfaceMode,
    force: bool,
    create_claude_md: bool,
) -> Option<RulesSyncStatus> {
    let cfg = load_config_checked(root).ok()?;
    if !cfg.enabled || !cfg.idioms_enabled {
        return None;
    }
    let idiom_set = load_project_idioms(root).ok()?;
    if !idiom_set.enabled {
        return None;
    }
    let _table_check = format_pinned_idiom_table(&idiom_set, MAX_PINNED_IDIOMS_TABLE_TOKENS)?;
    let mut pinned = idiom_set.pinned();
    pinned.sort_by(|a, b| {
        b.net_token_savings
            .cmp(&a.net_token_savings)
            .then_with(|| b.occurrences.cmp(&a.occurrences))
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut entries: Vec<PinnedIdiomEntry> = pinned
        .into_iter()
        .take(MAX_PINNED_IDIOMS_COUNT)
        .map(|def| PinnedIdiomEntry {
            signature: def.signature(),
            summary: def
                .description
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| compact_template_body(&def.template)),
        })
        .collect();
    while !entries.is_empty() {
        let rendered = format_pinned_idioms_section(&entries)?;
        if count_bpe_tokens(&rendered) <= MAX_PINNED_IDIOMS_TABLE_TOKENS {
            break;
        }
        entries.pop();
    }
    if entries.is_empty() {
        return None;
    }
    Some(sync_project_workspace_rules_with_idioms(
        root,
        true,
        mode,
        force,
        create_claude_md,
        &entries,
    ))
}

pub fn format_pinned_idioms_for_mcp(project_root: &Path) -> Option<String> {
    let cfg = load_config_checked(project_root).ok()?;
    if !cfg.enabled || !cfg.idioms_enabled {
        return None;
    }
    let idiom_set = load_project_idioms(project_root).ok()?;
    format_pinned_idiom_table(&idiom_set, MAX_PINNED_IDIOMS_TABLE_TOKENS)
}

fn should_skip_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "node_modules"
            | "target"
            | ".aice-build"
            | ".aice-cache"
            | "vendor"
            | "dist"
            | "build"
            | "__pycache__"
            | ".venv"
    )
}

fn is_scannable_source_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    !matches!(
        ext.to_ascii_lowercase().as_str(),
        "json" | "jsonl" | "md" | "txt" | "lock" | "log" | "csv" | "svg" | "toml" | "yaml" | "yml"
    )
}

fn collect_scan_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    visited: &mut BTreeSet<PathBuf>,
    total_lines: &mut usize,
    out: &mut Vec<(String, String)>,
) {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCAN_FILES || *total_lines >= MAX_SCAN_TOTAL_LINES {
        return;
    }
    if let Ok(canon) = std::fs::canonicalize(dir)
        && !visited.insert(canon)
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if out.len() >= MAX_SCAN_FILES || *total_lines >= MAX_SCAN_TOTAL_LINES {
            break;
        }
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if p.is_dir() {
            if !should_skip_dir(name) {
                collect_scan_files(root, &p, depth + 1, visited, total_lines, out);
            }
            continue;
        }
        if !p.is_file() || !is_scannable_source_file(&p) {
            continue;
        }
        let Ok(meta) = p.metadata() else { continue };
        if meta.len() == 0 || meta.len() > MAX_SCAN_FILE_BYTES {
            continue;
        }
        if probe_file(&p) != BinaryProbeResult::Text {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&p) else {
            continue;
        };
        let line_count = content.lines().count();
        if line_count < 5 || *total_lines + line_count > MAX_SCAN_TOTAL_LINES {
            continue;
        }
        *total_lines += line_count;
        let rel = p
            .strip_prefix(root)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        out.push((rel, content));
    }
}

pub(crate) fn scan_workspace_idiom_candidates(project_root: &Path) -> Vec<IdiomCandidate> {
    if !project_root.is_dir() {
        return Vec::new();
    }
    let mut files = Vec::new();
    let mut visited = BTreeSet::new();
    let mut total_lines = 0usize;
    collect_scan_files(project_root, project_root, 0, &mut visited, &mut total_lines, &mut files);
    if files.is_empty() {
        return Vec::new();
    }
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    scan_boilerplate_candidates(&refs, &ScanConfig::default())
}

fn tier_label(tier: IdiomTier) -> &'static str {
    match tier {
        IdiomTier::Pinned => "pinned",
        IdiomTier::Local => "local",
    }
}

pub(crate) fn format_idiom_candidates_text(candidates: &[IdiomCandidate]) -> String {
    if candidates.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "Boilerplate Idiom Candidates (5-25L, >=3x, break-even gated; add to .aice-idioms.json):\n",
    );
    for c in candidates.iter().take(8) {
        let sig = format!("{}({})", c.suggested_name, c.params.join(", "));
        let locs: Vec<String> = c
            .locations
            .iter()
            .take(3)
            .map(|l| format!("{}:L{}-L{}", l.file, l.start_line, l.end_line))
            .collect();
        let _ = writeln!(
            out,
            "  - {} [tier={}, {}L, {}x, ~{}t/occ, +{}t net] ({})",
            sig,
            tier_label(c.suggested_tier),
            c.line_count,
            c.occurrences,
            c.tokens_saved_per_occ,
            c.total_net_tokens_saved,
            locs.join(", ")
        );
    }
    out
}

pub(crate) fn inject_idiom_candidates_json(mut json: String, candidates: &[IdiomCandidate]) -> String {
    let mut arr = String::from("[\n");
    for (i, c) in candidates.iter().enumerate() {
        if i > 0 {
            arr.push_str(",\n");
        }
        arr.push_str("    {\"suggestedName\": ");
        escape_json_str(&c.suggested_name, &mut arr);
        arr.push_str(", \"params\": [");
        for (pi, p) in c.params.iter().enumerate() {
            if pi > 0 {
                arr.push_str(", ");
            }
            escape_json_str(p, &mut arr);
        }
        let _ = write!(
            arr,
            "], \"lineCount\": {}, \"occurrences\": {}, \"tokensSavedPerOcc\": {}, \"totalNetTokensSaved\": {}, \"suggestedTier\": ",
            c.line_count, c.occurrences, c.tokens_saved_per_occ, c.total_net_tokens_saved
        );
        escape_json_str(tier_label(c.suggested_tier), &mut arr);
        arr.push_str(", \"template\": ");
        escape_json_str(&c.template, &mut arr);
        arr.push_str(", \"locations\": [");
        for (li, loc) in c.locations.iter().enumerate() {
            if li > 0 {
                arr.push_str(", ");
            }
            arr.push_str("{\"file\": ");
            escape_json_str(&loc.file, &mut arr);
            let _ = write!(arr, ", \"startLine\": {}, \"endLine\": {}}}", loc.start_line, loc.end_line);
        }
        arr.push_str("]}");
    }
    if candidates.is_empty() {
        arr = "[]".to_string();
    } else {
        arr.push_str("\n  ]");
    }
    let trimmed = json.trim_end();
    if let Some(prefix) = trimmed.strip_suffix('}') {
        let prefix = prefix.trim_end();
        json = format!("{prefix},\n  \"idiomCandidates\": {arr}\n}}\n");
    }
    json
}
