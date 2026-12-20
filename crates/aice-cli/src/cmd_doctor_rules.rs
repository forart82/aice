use std::path::Path;

use aice_governance::load_config_checked;
use aice_governance::rules_markdown::extract_version_from_markdown;

use crate::cmd_doctor::{CURRENT_VERSION, CheckStatus, DoctorCheck, make_check};

pub(crate) const GEMINI_CONFLICT_SUMMARY: &str =
    "global ~/.gemini/GEMINI.md has conflicting 150-line whole-file read rule alongside AICE MCP block";
pub(crate) const GEMINI_CONFLICT_FIX: &str =
    "Narrow or remove the 150-line whole-file read rule in ~/.gemini/GEMINI.md (use :outline/search/symbol first)";

/// Read-only inspection of `~/.gemini/GEMINI.md` for a conflicting 150-line whole-file
/// read rule living alongside an active AICE MCP directive block. Never mutates user files.
pub(crate) fn check_global_gemini_conflict(home: &Path) -> Option<String> {
    let md_path = home.join(".gemini/GEMINI.md");
    let raw = std::fs::read_to_string(&md_path).ok()?;
    extract_version_from_markdown(&raw)?;
    let mut fence: Option<(char, usize)> = None;
    let mut in_aice = false;
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if let Some(ch) = trimmed.chars().next().filter(|&c| c == '`' || c == '~') {
            let count = trimmed.chars().take_while(|&c| c == ch).count();
            let rest = &trimmed[count..];
            if count >= 3 {
                match fence {
                    None if ch == '~' || !rest.contains('`') => { fence = Some((ch, count)); continue; }
                    Some((fch, flen)) if ch == fch && count >= flen && rest.trim().is_empty() => { fence = None; continue; }
                    _ => {}
                }
            }
        }
        if fence.is_some() {
            continue;
        }
        let t = line.trim();
        if t.starts_with("<!--") && t.contains("AICE:START") {
            in_aice = true;
            continue;
        }
        if in_aice {
            if t.starts_with("<!--") && t.contains("AICE:END") {
                in_aice = false;
            }
            continue;
        }
        let low = line.to_ascii_lowercase();
        let mentions_150_line = low.contains("150") && low.contains("line");
        let mentions_read_rule = ["whole", "entire", "full", "view_file", "read_file", "start_line"]
            .iter()
            .any(|kw| low.contains(kw));
        if mentions_150_line && mentions_read_rule {
            return Some(format!(
                "conflicting GEMINI.md rule (L{}): 150-line whole-file read rule alongside AICE MCP block",
                idx + 1
            ));
        }
    }
    None
}

pub(crate) fn check_agents_rules(root: &Path) -> DoctorCheck {
    let (id, name) = ("agents_rules", "AGENTS.md rules sync");
    let p = root.join("AGENTS.md");
    let disabled = load_config_checked(root).is_ok_and(|c| !c.enabled);
    if !p.is_file() {
        if disabled {
            return make_check(id, name, CheckStatus::Pass, "AICE disabled in workspace; AGENTS.md omitted cleanly".into(), Vec::new(), None);
        }
        return make_check(id, name, CheckStatus::Pass, "no project AGENTS.md needed (global MCP + ~/.gemini/GEMINI.md rules active by default; opt out with aice.config.json {\"enabled\": false})".into(), Vec::new(), None);
    }
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return make_check(id, name, CheckStatus::Warn, format!("cannot read {}", p.display()), Vec::new(), Some("aice enable"));
    };
    if disabled {
        return match extract_version_from_markdown(&raw) {
            Some(v) => make_check(
                id,
                name,
                CheckStatus::Warn,
                format!("AGENTS.md still contains AICE:START v{v} while AICE is disabled"),
                Vec::new(),
                Some("aice disable"),
            ),
            None => make_check(
                id,
                name,
                CheckStatus::Pass,
                "AICE disabled in workspace; AGENTS.md has no AICE directive".into(),
                Vec::new(),
                None,
            ),
        };
    }
    match extract_version_from_markdown(&raw) {
        Some(v) if v == CURRENT_VERSION => make_check(id, name, CheckStatus::Pass, format!("AGENTS.md synced (AICE:START v{v})"), Vec::new(), None),
        Some(v) => make_check(id, name, CheckStatus::Warn, format!("AGENTS.md directive stale (found v{v}, expected v{CURRENT_VERSION})"), Vec::new(), Some("aice enable")),
        None if raw.len() > aice_governance::MAX_AGENTS_MD_BYTES => make_check(
            id,
            name,
            CheckStatus::Warn,
            format!("AGENTS.md exceeds {}B cap ({}B) and is missing AICE:START v{CURRENT_VERSION} directive", aice_governance::MAX_AGENTS_MD_BYTES, raw.len()),
            Vec::new(),
            Some("aice enable --force"),
        ),
        None => make_check(id, name, CheckStatus::Warn, format!("AGENTS.md missing AICE:START v{CURRENT_VERSION} directive"), Vec::new(), Some("aice enable")),
    }
}
