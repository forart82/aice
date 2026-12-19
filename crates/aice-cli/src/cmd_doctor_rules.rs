use std::path::Path;

use aice_governance::load_config_checked;
use aice_governance::rules_markdown::extract_version_from_markdown;

use crate::cmd_doctor::{CURRENT_VERSION, CheckStatus, DoctorCheck, make_check};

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
