use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use aice_governance::agents_hooks_script::render_pre_tool_use_script;
use aice_governance::{AgentActionResult, HookMode, hook_script_path};
use aice_telemetry::{RoutingHealthSummary, ledger::resolve_gains_path, load_telemetry_events};

use crate::cmd_doctor::{CURRENT_VERSION, CheckStatus, DoctorCheck, make_check};

fn resolve_claude_settings_path(home: &Path) -> PathBuf {
    if std::env::var("AICE_AGENT_HOME").ok().filter(|v| !v.trim().is_empty()).is_none()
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
        return dir.join("settings.json");
    }
    home.join(".claude/settings.json")
}

fn extract_hook_script_version(content: &str) -> Option<&str> {
    for line in content.lines().take(4) {
        if let Some(rest) = line.strip_prefix("# aice-pre-tool-use-hook v") {
            return rest.split_whitespace().next();
        }
    }
    None
}

pub(crate) fn inspect_wired_hook_warnings(res: &AgentActionResult) -> Vec<String> {
    let mut warns = Vec::new();
    let any_hook_active = res.agents.iter().any(|a| a.hook_mode == Some(HookMode::Active));
    let script_path = hook_script_path(&res.home_dir);

    if any_hook_active {
        if !script_path.is_file() {
            warns.push(format!("hook wired but script missing: {}", script_path.display()));
        } else {
            match std::fs::read_to_string(&script_path) {
                Err(e) => warns.push(format!("cannot read {}: {e}", script_path.display())),
                Ok(actual) => match extract_hook_script_version(&actual) {
                    Some(v) if v != CURRENT_VERSION => warns.push(format!(
                        "pre_tool_use.py stale (found v{v}, expected v{CURRENT_VERSION})"
                    )),
                    None => warns.push(format!(
                        "pre_tool_use.py missing v{CURRENT_VERSION} version header"
                    )),
                    Some(_) => {
                        let expected = render_pre_tool_use_script(HookMode::Active);
                        if actual != expected {
                            warns.push(format!(
                                "pre_tool_use.py content out of sync with v{CURRENT_VERSION}"
                            ));
                        }
                    }
                },
            }
        }
    }

    let hook_cfg_files = [
        resolve_claude_settings_path(&res.home_dir),
        res.home_dir.join(".gemini/config/hooks.json"),
        res.home_dir.join(".gemini/settings.json"),
    ];
    for p in hook_cfg_files {
        if let Ok(raw) = std::fs::read_to_string(&p)
            && raw.contains("pre_tool_use.py")
            && (raw.contains("--hook=nudge")
                || raw.contains("--hook=strict")
                || raw.contains("--hook nudge")
                || raw.contains("--hook strict"))
        {
            warns.push(format!(
                "legacy hook mode flag in {} (upgrade to --hook=active)",
                p.display()
            ));
        }
    }

    warns
}

fn find_link_in_chain(path: &Path) -> Option<(PathBuf, PathBuf)> {
    if let Ok(target) = std::fs::read_link(path) {
        return Some((path.to_path_buf(), target));
    }
    let tmp_raw = std::env::temp_dir();
    let tmp_canon = std::fs::canonicalize(&tmp_raw).ok();
    let home_raw = std::env::var_os("HOME").map(PathBuf::from);
    let mut cur = path.to_path_buf();
    while cur.pop() {
        if cur == Path::new("/")
            || cur == tmp_raw
            || tmp_canon.as_deref() == Some(cur.as_path())
            || home_raw.as_deref() == Some(cur.as_path())
        {
            break;
        }
        if let Ok(target) = std::fs::read_link(&cur) {
            return Some((cur, target));
        }
    }
    None
}

pub(crate) fn linked_path_target(cwd: &Path, root: &Path) -> Option<(PathBuf, PathBuf)> {
    if let Some(hit) = find_link_in_chain(cwd).or_else(|| find_link_in_chain(root)) {
        return Some(hit);
    }
    if let Some(pwd_os) = std::env::var_os("PWD") {
        let pwd = PathBuf::from(pwd_os);
        if pwd.is_absolute()
            && let (Ok(pc), Ok(cc)) = (std::fs::canonicalize(&pwd), std::fs::canonicalize(cwd))
            && pc == cc
        {
            return find_link_in_chain(&pwd);
        }
    }
    None
}

fn count_telemetry_ops(path: &Path) -> Option<usize> {
    const FAST_PATH_BYTES: u64 = 256 * 1024;
    const TAIL_SAMPLE_BYTES: u64 = 64 * 1024;
    let meta = std::fs::metadata(path).ok()?;
    let len = meta.len();
    if len <= FAST_PATH_BYTES {
        return Some(load_telemetry_events(path, false).len());
    }
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(len - TAIL_SAMPLE_BYTES)).ok()?;
    let mut tail = Vec::with_capacity(TAIL_SAMPLE_BYTES as usize);
    file.read_to_end(&mut tail).ok()?;
    let slice = match tail.iter().position(|&b| b == b'\n') {
        Some(idx) if idx + 1 < tail.len() => &tail[idx + 1..],
        _ => tail.as_slice(),
    };
    let tail_ops = slice
        .split(|&b| b == b'\n')
        .filter(|line| {
            let s = line.trim_ascii();
            s.first() == Some(&b'{') && s.last() == Some(&b'}')
        })
        .count();
    if tail_ops == 0 || slice.is_empty() {
        return Some(tail_ops);
    }
    let est = ((len as u128 * tail_ops as u128) / slice.len() as u128).max(tail_ops as u128);
    Some(est.min(usize::MAX as u128) as usize)
}

pub(crate) fn check_telemetry_ledger(routing: &RoutingHealthSummary) -> DoctorCheck {
    let (id, name) = ("telemetry_ledger", "Telemetry ledger");
    let path = resolve_gains_path();
    if path.is_dir() {
        return make_check(id, name, CheckStatus::Warn, format!("telemetry ledger path is a directory, expected file: {}", path.display()), Vec::new(), Some("Set AICE_TELEMETRY_PATH to a file path or unset it"));
    }
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    if dir.exists() && !dir.is_dir() {
        return make_check(id, name, CheckStatus::Warn, format!("telemetry parent path is not a directory: {}", dir.display()), Vec::new(), Some("Fix AICE_TELEMETRY_DIR or AICE_HOME"));
    }
    let mut anc = dir.to_path_buf();
    while !anc.exists() && anc.pop() {}
    let dir_rw = anc.is_dir() && std::fs::read_dir(&anc).is_ok() && std::fs::metadata(&anc).is_ok_and(|m| !m.permissions().readonly());
    if !dir_rw {
        return make_check(id, name, CheckStatus::Warn, format!("telemetry directory not readable/writable: {}", anc.display()), Vec::new(), Some("Check directory permissions or set AICE_TELEMETRY_DIR"));
    }
    if routing.routing_path.is_dir() {
        return make_check(id, name, CheckStatus::Warn, format!("routing ledger path is a directory: {}", routing.routing_path.display()), Vec::new(), Some("Unset AICE_ROUTING_TELEMETRY_PATH or point it to routing.jsonl"));
    }
    if !routing.parent_writable || (routing.exists && (!routing.readable || !routing.writable)) {
        return make_check(id, name, CheckStatus::Warn, format!("routing ledger not readable/writable: {}", routing.routing_path.display()), Vec::new(), Some("Check permissions on routing.jsonl"));
    }
    let rs = &routing.stats;
    let route_note = format!(
        "routing: {} events (direct={}, hook_routed={}, fallback={})",
        routing.event_count, rs.direct_ops, rs.hook_routed_ops, rs.fallback_ops
    );
    if path.is_file() {
        let writable = std::fs::metadata(&path).is_ok_and(|m| !m.permissions().readonly());
        let readable_ops = if std::fs::File::open(&path).is_ok() { count_telemetry_ops(&path) } else { None };
        let Some(ops) = readable_ops.filter(|_| writable) else {
            return make_check(id, name, CheckStatus::Warn, format!("telemetry ledger file not readable/writable: {}", path.display()), Vec::new(), Some("Check permissions on telemetry ledger file"));
        };
        make_check(id, name, CheckStatus::Pass, format!("readable & writable ({}; {ops} recorded ops; {route_note})", path.display()), Vec::new(), None)
    } else {
        make_check(id, name, CheckStatus::Pass, format!("dir readable & writable ({}; 0 recorded ops yet; {route_note})", path.display()), Vec::new(), None)
    }
}
