use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::escape_json_str;

use crate::budget::count_cl100k_exact;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryEntry {
    pub rel_path: String,
    pub lines: usize,
    pub bytes: u64,
}

fn fmt_entry_item(name: &str, lines: usize, depth: Option<usize>, dirs_only: bool) -> String {
    if dirs_only {
        let clean = name.trim_end_matches('/');
        format!("{clean}/")
    } else if depth.is_some() && lines <= 120 {
        name.to_string()
    } else {
        format!("{name} ({lines}L)")
    }
}

struct OutputGroup {
    prefix: String,
    items: Vec<String>,
}

fn render_groups(groups: &[OutputGroup], limit_items: usize) -> String {
    let mut rem_keep = limit_items;
    let mut lines = Vec::new();
    for g in groups {
        if rem_keep == 0 {
            break;
        }
        let take = rem_keep.min(g.items.len());
        lines.push(format!("{}{}", g.prefix, g.items[..take].join(", ")));
        rem_keep -= take;
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DiscoveryFmtOpts {
    pub depth: Option<usize>,
    pub max_tokens: usize,
    pub max_bytes: Option<usize>,
    pub dirs_only: bool,
    pub is_mcp: bool,
}

fn fits_budget(text: &str, opts: DiscoveryFmtOpts) -> bool {
    opts.max_bytes.is_none_or(|b| text.len() <= b) && count_cl100k_exact(text) <= opts.max_tokens
}

pub fn format_discovery_text(
    entries: &[DiscoveryEntry],
    boundary_dirs: &[String],
    depth: Option<usize>,
    max_tokens: usize,
) -> String {
    format_discovery_text_with_dirs(entries, boundary_dirs, depth, max_tokens, false)
}

pub fn format_discovery_text_with_dirs(
    entries: &[DiscoveryEntry],
    boundary_dirs: &[String],
    depth: Option<usize>,
    max_tokens: usize,
    dirs_only: bool,
) -> String {
    format_discovery_text_with_opts(
        entries,
        boundary_dirs,
        DiscoveryFmtOpts { depth, max_tokens, max_bytes: None, dirs_only, is_mcp: false },
    )
}

pub fn format_discovery_text_with_opts(
    entries: &[DiscoveryEntry],
    boundary_dirs: &[String],
    opts: DiscoveryFmtOpts,
) -> String {
    let (depth, dirs_only) = (opts.depth, opts.dirs_only);
    if entries.is_empty() && boundary_dirs.is_empty() {
        return if !opts.is_mcp || opts.max_tokens == 0 || opts.max_bytes == Some(0) {
            String::new()
        } else {
            "// No files found\n".to_string()
        };
    }

    let mut groups: Vec<OutputGroup> = Vec::new();
    if entries.len() <= 3 && boundary_dirs.is_empty() {
        for e in entries {
            groups.push(OutputGroup {
                prefix: String::new(),
                items: vec![fmt_entry_item(&e.rel_path, e.lines, depth, dirs_only)],
            });
        }
    } else {
        let mut by_dir: BTreeMap<String, Vec<&DiscoveryEntry>> = BTreeMap::new();
        for e in entries {
            let dir = e
                .rel_path
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default();
            by_dir.entry(dir).or_default().push(e);
        }
        if let Some(root_files) = by_dir.remove("") {
            let joined = root_files
                .iter()
                .map(|e| fmt_entry_item(&e.rel_path, e.lines, depth, dirs_only))
                .collect();
            groups.push(OutputGroup {
                prefix: String::new(),
                items: joined,
            });
        }
        for (dir, items) in &by_dir {
            if items.len() > 1 {
                let names = items
                    .iter()
                    .map(|e| {
                        let base = e.rel_path.rsplit('/').next().unwrap_or(&e.rel_path);
                        fmt_entry_item(base, e.lines, depth, dirs_only)
                    })
                    .collect();
                groups.push(OutputGroup {
                    prefix: format!("{dir}/: "),
                    items: names,
                });
            } else if let Some(only) = items.first() {
                groups.push(OutputGroup {
                    prefix: String::new(),
                    items: vec![fmt_entry_item(&only.rel_path, only.lines, depth, dirs_only)],
                });
            }
        }
        for bd in boundary_dirs {
            let clean = bd.trim_end_matches('/');
            if !clean.is_empty() && !by_dir.contains_key(clean) {
                groups.push(OutputGroup {
                    prefix: String::new(),
                    items: vec![format!("{clean}/")],
                });
            }
        }
    }

    let total_items: usize = groups.iter().map(|g| g.items.len()).sum();
    let full = render_groups(&groups, total_items);
    if fits_budget(&full, opts) {
        return full;
    }
    if opts.max_tokens == 0 || opts.max_bytes == Some(0) {
        return String::new();
    }

    let mut lo = 0usize;
    let mut hi = total_items.saturating_sub(1);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let rem = total_items - mid;
        let hint = discovery_footer(rem, opts);
        let body = render_groups(&groups, mid);
        let candidate = format!("{body}{hint}");
        if fits_budget(&candidate, opts) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }

    let rem = total_items - lo;
    let body = render_groups(&groups, lo);
    if rem == 0 {
        body
    } else {
        let footer = discovery_footer(rem, opts);
        let candidate = format!("{body}{footer}");
        if fits_budget(&candidate, opts) {
            candidate
        } else {
            discovery_footer(total_items, opts)
        }
    }
}

fn discovery_footer(rem: usize, opts: DiscoveryFmtOpts) -> String {
    if rem == 0 || opts.max_tokens == 0 || opts.max_bytes == Some(0) {
        return String::new();
    }
    let long = if opts.is_mcp {
        format!("// +{rem} more entries (narrow with path:\"<subdir>/\" or glob:\"*.ext\")\n")
    } else {
        format!("// +{rem} more entries (use aice find <subdir> or aice search <pat> <dir>)\n")
    };
    let med = format!("// +{rem} more entries\n");
    let short = format!("// +{rem} more\n");
    for cand in [long.as_str(), med.as_str(), short.as_str(), "// ...\n"] {
        if fits_budget(cand, opts) {
            return cand.to_string();
        }
    }
    String::new()
}

pub fn format_discovery_json(project_root: &Path, entries: &[DiscoveryEntry]) -> String {
    let mut out = String::from("{\n  \"mode\": \"files\",\n  \"projectRoot\": ");
    escape_json_str(&project_root.display().to_string(), &mut out);
    out.push_str(",\n  \"count\": ");
    out.push_str(&entries.len().to_string());
    out.push_str(",\n  \"files\": [");
    if entries.is_empty() {
        out.push_str("]\n}\n");
        return out;
    }
    out.push('\n');
    for (idx, e) in entries.iter().enumerate() {
        if idx > 0 {
            out.push_str(",\n");
        }
        let size_kb = if e.bytes == 0 {
            "0".to_string()
        } else {
            let rounded = (((e.bytes as f64) / 1024.0) * 10.0).round() / 10.0;
            format!("{:.1}", rounded.max(0.1))
        };
        out.push_str("    {\n      \"path\": ");
        escape_json_str(&e.rel_path, &mut out);
        out.push_str(&format!(
            ",\n      \"lines\": {},\n      \"bytes\": {},\n      \"sizeKB\": {}\n    }}",
            e.lines, e.bytes, size_kb
        ));
    }
    out.push_str("\n  ]\n}\n");
    out
}

pub(crate) fn format_empty_discovery_notice(
    query: Option<&str>,
    targets: &[String],
    opts: DiscoveryFmtOpts,
) -> String {
    if opts.max_tokens == 0 || opts.max_bytes == Some(0) {
        return String::new();
    }
    let scope = if targets.is_empty() { ".".to_string() } else { targets.join(", ") };
    match query.map(str::trim).filter(|s| !s.is_empty()) {
        Some(q) => format!("// No files matched \"{q}\" in {scope}\n"),
        None => format!("// No files found in {scope} (empty directory)\n"),
    }
}

pub fn build_fd_baseline(entries: &[DiscoveryEntry], boundary_dirs: &[String]) -> String {
    let mut all: Vec<String> = Vec::with_capacity(entries.len() + boundary_dirs.len());
    for bd in boundary_dirs {
        let clean = bd.trim_end_matches('/');
        if !clean.is_empty() {
            all.push(format!("{clean}/"));
        }
    }
    for e in entries {
        all.push(e.rel_path.clone());
    }
    all.sort();
    all.dedup();
    if all.is_empty() {
        String::new()
    } else {
        format!("{}\n", all.join("\n"))
    }
}
