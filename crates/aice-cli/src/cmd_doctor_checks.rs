use std::ffi::OsStr;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use aice_governance::{JsonValue, load_config_checked, parse_json};

use crate::cmd_doctor::{CURRENT_VERSION, CheckStatus, DoctorCheck, make_check};
use crate::mcp_framing::{FrameEvent, McpFrameReader};
use crate::mcp_schemas::{build_initialize_result_for, build_tools_list_result};
use crate::mcp_server::{MCP_EXPOSED_TOOLS, is_supported_mcp_tool};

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

pub fn scan_path_for_aice(path_var: Option<&OsStr>) -> Vec<(PathBuf, PathBuf)> {
    let Some(raw_path) = path_var else {
        return Vec::new();
    };
    let bin_name = if cfg!(windows) { "aice.exe" } else { "aice" };
    let mut found: Vec<(PathBuf, PathBuf)> = Vec::new();
    for dir in std::env::split_paths(raw_path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let cand = dir.join(bin_name);
        if cand.is_file() && is_executable(&cand) {
            let canon = std::fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
            if !found.iter().any(|(_, existing)| existing == &canon) {
                found.push((cand, canon));
            }
        }
    }
    found
}

pub fn check_binary_path_with(path_var: Option<&OsStr>, current_exe: Option<&Path>) -> DoctorCheck {
    let (id, name) = ("binary_path", "Binary & PATH hygiene");
    let found = scan_path_for_aice(path_var);
    let cur_canon = current_exe.map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    let paths: Vec<String> = found.iter().map(|(p, _)| p.display().to_string()).collect();
    if found.len() > 1 {
        return make_check(
            id,
            name,
            CheckStatus::Warn,
            format!("{} aice binaries found on PATH (shadow copies detected)", found.len()),
            paths,
            Some("Remove duplicate aice binaries so only one remains on PATH"),
        );
    }
    if found.is_empty() {
        let det = current_exe
            .map(|p| vec![format!("running: {}", p.display())])
            .unwrap_or_default();
        return make_check(
            id,
            name,
            CheckStatus::Warn,
            "no executable 'aice' found on PATH".into(),
            det,
            Some("Add the directory containing 'aice' (e.g. ~/.local/bin) to PATH"),
        );
    }
    if cur_canon.as_deref() == Some(found[0].1.as_path()) {
        make_check(
            id,
            name,
            CheckStatus::Pass,
            format!("single aice binary on PATH matches current executable ({})", paths[0]),
            paths,
            None,
        )
    } else {
        let mut det = paths;
        if let Some(cur) = current_exe {
            det.push(format!("running: {}", cur.display()));
        }
        make_check(
            id,
            name,
            CheckStatus::Warn,
            format!(
                "PATH resolves 'aice' to {} (differs from running executable)",
                found[0].0.display()
            ),
            det,
            Some("Ensure PATH points to the active aice binary"),
        )
    }
}

pub fn validate_mcp_smoke_responses(
    init_resp: &JsonValue,
    tools_resp: &JsonValue,
) -> Result<Vec<String>, String> {
    let io = init_resp.as_object().ok_or("initialize response is not a JSON object")?;
    if io.get("jsonrpc").and_then(JsonValue::as_str) != Some("2.0")
        || io.get("id").and_then(JsonValue::as_i64) != Some(1)
    {
        return Err("initialize response missing jsonrpc 2.0 / id 1".into());
    }
    let ires = io.get("result").and_then(JsonValue::as_object).ok_or("initialize missing result")?;
    if ires.get("protocolVersion").and_then(JsonValue::as_str) != Some("2024-11-05") {
        return Err("unexpected MCP protocolVersion".into());
    }
    let sinfo = ires.get("serverInfo").and_then(JsonValue::as_object).ok_or("missing serverInfo")?;
    if sinfo.get("name").and_then(JsonValue::as_str) != Some("aice-mcp")
        || sinfo.get("version").and_then(JsonValue::as_str) != Some(CURRENT_VERSION)
    {
        return Err("MCP serverInfo name/version mismatch".into());
    }
    let has_tools_cap = ires
        .get("capabilities")
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("tools"))
        .is_some_and(|t| t.as_object().is_some());
    if !has_tools_cap {
        return Err("MCP capabilities.tools missing".into());
    }
    let to = tools_resp.as_object().ok_or("tools/list response is not a JSON object")?;
    if to.get("jsonrpc").and_then(JsonValue::as_str) != Some("2.0")
        || to.get("id").and_then(JsonValue::as_i64) != Some(2)
    {
        return Err("tools/list response missing jsonrpc 2.0 / id 2".into());
    }
    let tools = to
        .get("result")
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("tools"))
        .and_then(JsonValue::as_array)
        .ok_or("tools/list missing result.tools array")?;
    let mut names = Vec::with_capacity(tools.len());
    for t in tools {
        let obj = t.as_object().ok_or("tool entry is not an object")?;
        let n = obj
            .get("name")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("tool missing name")?;
        if obj.get("description").and_then(JsonValue::as_str).is_none_or(str::is_empty) {
            return Err(format!("tool '{n}' missing description"));
        }
        if obj.get("inputSchema").and_then(JsonValue::as_object).is_none() {
            return Err(format!("tool '{n}' missing inputSchema object"));
        }
        if !is_supported_mcp_tool(n) {
            return Err(format!("unsupported MCP tool exposed: '{n}'"));
        }
        names.push(n.to_string());
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    if refs != MCP_EXPOSED_TOOLS {
        return Err(format!("expected tools {MCP_EXPOSED_TOOLS:?}, got {refs:?}"));
    }
    Ok(names)
}

pub(crate) fn check_mcp_smoke() -> DoctorCheck {
    let (id, name) = ("mcp_smoke", "In-process MCP smoke test");
    let init_body = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"aice-doctor\",\"version\":\"{CURRENT_VERSION}\"}}}}}}"
    );
    let list_body = "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n";
    let wire = format!("Content-Length: {}\r\n\r\n{init_body}{list_body}", init_body.len());
    let mut reader = McpFrameReader::new(Cursor::new(wire.into_bytes()));
    let run = (|| -> Result<Vec<String>, String> {
        let Ok(Some(FrameEvent::Message(req1))) = reader.next_frame() else {
            return Err("failed to parse Content-Length initialize frame".into());
        };
        if !reader.is_framed()
            || req1.as_object().and_then(|o| o.get("method")).and_then(JsonValue::as_str)
                != Some("initialize")
        {
            return Err("initialize frame dispatch mismatch".into());
        }
        let init_res = build_initialize_result_for(req1.as_object().and_then(|o| o.get("params")));
        let init_wire = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}}", init_res.to_compact_string());
        let init_parsed = parse_json(&init_wire).map_err(|e| format!("invalid initialize JSON: {e}"))?;

        let Ok(Some(FrameEvent::Message(req2))) = reader.next_frame() else {
            return Err("failed to parse tools/list frame".into());
        };
        if req2.as_object().and_then(|o| o.get("method")).and_then(JsonValue::as_str)
            != Some("tools/list")
        {
            return Err("tools/list frame dispatch mismatch".into());
        }
        let list_res = build_tools_list_result();
        let list_wire = format!("{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}}", list_res.to_compact_string());
        let list_parsed = parse_json(&list_wire).map_err(|e| format!("invalid tools/list JSON: {e}"))?;
        if !matches!(reader.next_frame(), Ok(None)) {
            return Err("MCP frame reader did not reach clean EOF".into());
        }
        validate_mcp_smoke_responses(&init_parsed, &list_parsed)
    })();
    match run {
        Ok(tools) => make_check(
            id,
            name,
            CheckStatus::Pass,
            format!("JSON-RPC 2.0 initialize + tools/list ok (2 tools: {})", tools.join(", ")),
            tools,
            None,
        ),
        Err(err) => make_check(id, name, CheckStatus::Fail, err, Vec::new(), Some("Rebuild or reinstall aice")),
    }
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

fn linked_path_target(cwd: &Path, root: &Path) -> Option<(PathBuf, PathBuf)> {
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

pub(crate) fn check_workspace_config(cwd: &Path, root: &Path) -> DoctorCheck {
    let (id, name) = ("workspace_config", "Workspace config & root");
    if !cwd.is_dir() {
        return make_check(id, name, CheckStatus::Fail, format!("workspace directory does not exist: {}", cwd.display()), Vec::new(), None);
    }
    let has_cfg = root.join("aice.config.json").is_file();
    let linked = linked_path_target(cwd, root);
    match load_config_checked(root) {
        Err(e) => make_check(id, name, CheckStatus::Fail, format!("invalid aice.config.json: {e}"), Vec::new(), Some("Fix JSON in aice.config.json or run 'aice enable'")),
        Ok(cfg) => {
            let (mut warns, mut details, mut fix) = (Vec::new(), Vec::new(), None);
            if !has_cfg {
                warns.push(format!("aice.config.json missing (effective enabled: {})", cfg.enabled));
                fix = Some("aice enable");
            } else if !cfg.enabled {
                warns.push("aice.config.json has \"enabled\": false".into());
                fix = Some("aice enable");
            }
            if let Some((lp, target)) = linked {
                warns.push(format!("workspace path is a symbolic link ({} -> {})", lp.display(), target.display()));
                details.push(format!("link: {} -> {}", lp.display(), target.display()));
                if fix.is_none() {
                    fix = Some("Open workspace from canonical path");
                }
            }
            if !warns.is_empty() {
                make_check(id, name, CheckStatus::Warn, warns.join("; "), details, fix)
            } else {
                make_check(id, name, CheckStatus::Pass, format!("aice.config.json enabled: true, mode: {} (root: {})", cfg.surface_mode.as_str(), root.display()), details, None)
            }
        }
    }
}
