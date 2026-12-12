use std::path::{Path, PathBuf};

use crate::agents_formats::{
    has_aider_yaml_str, has_codex_toml_str, has_goose_yaml_str, has_json_mcp_str,
};
use crate::agents_hooks::{
    HookMode, detect_agy_hooks_json_mode, detect_json_pre_tool_use_hook_mode, hook_script_path,
};
use crate::agents_render::{
    AgentActionResult, AgentSetupOptions, AgentStatusEntry, SupportedAgentId,
};
use crate::rules_sync::{
    AICE_VERSION_STR, extract_markdown_directive_version, has_markdown_directive,
};

pub(crate) fn resolve_agent_home(override_home: Option<&Path>) -> PathBuf {
    if let Some(h) = override_home {
        return h.to_path_buf();
    }
    if let Ok(h) = std::env::var("AICE_AGENT_HOME")
        && !h.trim().is_empty()
    {
        return PathBuf::from(h);
    }
    if let Ok(h) = std::env::var("HOME")
        && !h.trim().is_empty()
    {
        return PathBuf::from(h);
    }
    PathBuf::from(".")
}

fn has_agent_home_override(override_home: Option<&Path>) -> bool {
    override_home.is_some()
        || std::env::var("AICE_AGENT_HOME").is_ok_and(|h| !h.trim().is_empty())
}

pub(crate) fn resolve_claude_paths(
    home: &Path,
    override_home: Option<&Path>,
) -> (PathBuf, PathBuf, PathBuf) {
    if !has_agent_home_override(override_home)
        && let Ok(cfg) = std::env::var("CLAUDE_CONFIG_DIR")
        && !cfg.trim().is_empty()
    {
        let raw = cfg.trim();
        let dir = if let Some(rest) = raw.strip_prefix("~/") {
            home.join(rest)
        } else if raw == "~" {
            home.to_path_buf()
        } else {
            PathBuf::from(raw)
        };
        return (dir.join(".claude.json"), dir.join("settings.json"), dir.join("CLAUDE.md"));
    }
    (home.join(".claude.json"), home.join(".claude/settings.json"), home.join(".claude/CLAUDE.md"))
}

pub(crate) fn resolve_aice_command(home: &Path, override_home: Option<&Path>) -> String {
    if !has_agent_home_override(override_home)
        && let Ok(exe) = std::env::current_exe()
        && exe.file_name().and_then(|n| n.to_str()) == Some("aice")
        && exe.is_file()
    {
        let canon = std::fs::canonicalize(&exe).unwrap_or(exe);
        if canon.is_absolute() {
            return canon.display().to_string();
        }
    }
    let local_bin = home.join(".local/bin/aice");
    if local_bin.is_absolute() && local_bin.is_file() && is_executable(&local_bin) {
        return local_bin.display().to_string();
    }
    if !has_agent_home_override(override_home)
        && let Some(found) = detect_binary_in_path(&["aice"])
        && found.is_absolute()
    {
        return found.display().to_string();
    }
    "aice".to_string()
}

pub(crate) fn read_if_file(p: &Path) -> Option<String> {
    p.is_file().then(|| std::fs::read_to_string(p).ok()).flatten()
}

pub(crate) fn read_file_strict(p: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(p) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Failed to read {}: {e}", p.display())),
    }
}

pub(crate) fn is_wsl_env() -> bool {
    std::env::var("WSL_DISTRO_NAME").is_ok_and(|v| !v.trim().is_empty())
        || std::env::var("WSL_INTEROP").is_ok_and(|v| !v.trim().is_empty())
}

fn is_wsl_drvfs_dir(dir: &Path) -> bool {
    let s = dir.to_string_lossy();
    let trimmed = s.trim_end_matches('/');
    let bytes = trimmed.as_bytes();
    bytes.len() >= 6
        && &bytes[..5] == b"/mnt/"
        && bytes[5].is_ascii_alphabetic()
        && (bytes.len() == 6 || bytes[6] == b'/')
}

pub fn detect_binary_in_path_with(
    names: &[&str],
    path_var: &std::ffi::OsStr,
    is_wsl: bool,
) -> Option<PathBuf> {
    for dir in std::env::split_paths(path_var) {
        if is_wsl && is_wsl_drvfs_dir(&dir) {
            continue;
        }
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() && is_executable(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

pub fn detect_binary_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    detect_binary_in_path_with(names, &path_var, is_wsl_env())
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

pub fn get_agents_status(opts: &AgentSetupOptions) -> AgentActionResult {
    let home = resolve_agent_home(opts.home_dir.as_deref());
    let filter = opts.agent.as_deref().and_then(SupportedAgentId::parse);
    let mut entries = Vec::new();
    for id in SupportedAgentId::all() {
        if filter.is_some_and(|f| f != id) {
            continue;
        }
        entries.push(inspect_single_agent(&home, opts.home_dir.as_deref(), id));
    }
    let any_outdated = entries
        .iter()
        .any(|e| e.prompt_path.is_some() && e.prompt_configured && e.rules_up_to_date == Some(false));
    let all_up_to_date = !any_outdated;
    AgentActionResult {
        home_dir: home,
        version: AICE_VERSION_STR.to_string(),
        all_rules_up_to_date: all_up_to_date,
        update_recommendation: if all_up_to_date {
            None
        } else {
            Some(format!("Run 'aice agents setup' to refresh agent rules to v{AICE_VERSION_STR}"))
        },
        agents: entries,
    }
}

fn inspect_single_agent(home: &Path, override_home: Option<&Path>, id: SupportedAgentId) -> AgentStatusEntry {
    let script_exists = hook_script_path(home).is_file();
    let detect_hook = |settings_path: &Path| -> HookMode {
        if !script_exists {
            return HookMode::Off;
        }
        read_if_file(settings_path)
            .and_then(|s| detect_json_pre_tool_use_hook_mode(&s))
            .unwrap_or(HookMode::Off)
    };
    let (bins, mcp_path, prompt_path, mcp_ok, prompt_ok, hook_mode) = match id {
        SupportedAgentId::Claude => {
            let (mcp, settings, prompt) = resolve_claude_paths(home, override_home);
            let ok = read_if_file(&mcp).is_some_and(|s| has_json_mcp_str(&s));
            let pok = has_markdown_directive(&prompt);
            (&["claude"][..], mcp, Some(prompt), ok, pok, Some(detect_hook(&settings)))
        }
        SupportedAgentId::Agy => {
            let s1 = home.join(".gemini/settings.json");
            let s2 = home.join(".gemini/config/mcp_config.json");
            let hooks_p = home.join(".gemini/config/hooks.json");
            let r = home.join(".gemini/config/rules/aice.md");
            let prompt = home.join(".gemini/GEMINI.md");
            let ok = read_if_file(&s1).is_some_and(|s| has_json_mcp_str(&s))
                && read_if_file(&s2).is_some_and(|s| has_json_mcp_str(&s));
            let pok = has_markdown_directive(&prompt) && has_markdown_directive(&r);
            let agy_hook = if !script_exists {
                HookMode::Off
            } else {
                read_if_file(&hooks_p)
                    .and_then(|s| detect_agy_hooks_json_mode(&s))
                    .unwrap_or(HookMode::Off)
            };
            (&["agy", "gemini"][..], s2, Some(prompt), ok, pok, Some(agy_hook))
        }
        SupportedAgentId::Codex => {
            let mcp = home.join(".codex/config.toml");
            let prompt = home.join(".codex/AGENTS.md");
            let ok = read_if_file(&mcp).is_some_and(|s| has_codex_toml_str(&s));
            let pok = has_markdown_directive(&prompt);
            (&["codex"][..], mcp, Some(prompt), ok, pok, None)
        }
        SupportedAgentId::Opencode => {
            let mcp = home.join(".config/opencode/opencode.json");
            let prompt = home.join(".config/opencode/AGENTS.md");
            let ok = read_if_file(&mcp).is_some_and(|s| has_json_mcp_str(&s));
            let pok = has_markdown_directive(&prompt);
            (&["opencode"][..], mcp, Some(prompt), ok, pok, None)
        }
        SupportedAgentId::Aider => {
            let mcp = home.join(".aider.conf.yml");
            let prompt = home.join(".aider/CONVENTIONS.md");
            let conv = prompt.display().to_string();
            let ok = read_if_file(&mcp).is_some_and(|s| has_aider_yaml_str(&s, &conv));
            let pok = has_markdown_directive(&prompt);
            (&["aider"][..], mcp, Some(prompt), ok, pok, None)
        }
        SupportedAgentId::Goose => {
            let mcp = home.join(".config/goose/config.yaml");
            let ok = read_if_file(&mcp).is_some_and(|s| has_goose_yaml_str(&s));
            (&["goose"][..], mcp, None, ok, false, None)
        }
        SupportedAgentId::Cursor => {
            let mcp = home.join(".cursor/mcp.json");
            let ok = read_if_file(&mcp).is_some_and(|s| has_json_mcp_str(&s));
            (&["cursor"][..], mcp, None, ok, false, None)
        }
    };
    let bin_path = detect_binary_in_path(bins);
    let (rules_version, rules_up_to_date) = if prompt_ok {
        let ver = prompt_path.as_deref().and_then(extract_markdown_directive_version);
        let upto = ver.as_deref() == Some(AICE_VERSION_STR);
        (ver, Some(upto))
    } else {
        (None, None)
    };
    AgentStatusEntry {
        id,
        display_name: id.display_name().to_string(),
        binary_detected: bin_path.is_some(),
        binary_path: bin_path,
        mcp_configured: mcp_ok,
        mcp_config_path: mcp_path,
        prompt_configured: prompt_ok,
        prompt_path,
        rules_version,
        rules_up_to_date,
        hook_mode,
        error: None,
    }
}
