use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aice_governance::{AdminAction, AdminOp, JsonValue, parse_json};
use aice_pipeline::StdoutWriter;

use crate::cmd_admin::run_admin;
use crate::mcp_framing::{FrameEvent, McpFrameReader};
use crate::mcp_map_read::handle_read;
use crate::mcp_map_write::handle_write;
use crate::mcp_schemas::{
    WorkspaceRootResolution, build_initialize_result_with_note, build_tools_list_result,
    resolve_workspace_root_detailed,
};

pub const MCP_EXPOSED_TOOLS: [&str; 2] = ["aice_read", "aice_splice"];

pub fn is_supported_mcp_tool(name: &str) -> bool {
    MCP_EXPOSED_TOOLS.contains(&name)
}

pub fn run_mcp(op: AdminOp, cwd: &Path) -> i32 {
    if let AdminAction::Mcp {
        generate_schemas: Some(_),
    } = op.action
    {
        return run_admin(op, cwd);
    }

    let stdin = std::io::stdin();
    let mut reader = McpFrameReader::new(stdin.lock());
    let mut session_cwd = cwd.to_path_buf();
    let mut initialized = false;
    let mut session_block: Option<String> = None;

    loop {
        match reader.next_frame() {
            Ok(None) => break,
            Ok(Some(FrameEvent::ParseError)) => {
                StdoutWriter::emit_mcp_error(
                    &JsonValue::Null,
                    -32700,
                    "Parse error",
                    reader.is_framed(),
                );
            }
            Ok(Some(FrameEvent::Message(msg))) => {
                let framed = reader.is_framed();
                let is_notif = msg
                    .as_object()
                    .is_some_and(|o| o.get("method").and_then(JsonValue::as_str).is_some() && matches!(o.get("id"), None | Some(JsonValue::Null)));
                let mut emitted = false;
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handle_message(
                        &msg,
                        &mut session_cwd,
                        &mut initialized,
                        &mut session_block,
                        framed,
                        &mut emitted,
                    );
                }));
                if res.is_err() && !is_notif && !emitted {
                    let req_id = msg
                        .as_object()
                        .and_then(|o| o.get("id"))
                        .cloned()
                        .unwrap_or(JsonValue::Null);
                    StdoutWriter::emit_mcp_error(
                        &req_id,
                        -32603,
                        "Internal error while handling MCP request",
                        framed,
                    );
                }
            }
            Err(_) => break,
        }
    }

    0
}

fn handle_message(
    msg: &JsonValue,
    session_cwd: &mut PathBuf,
    initialized: &mut bool,
    session_block: &mut Option<String>,
    framed: bool,
    emitted: &mut bool,
) {
    let Some(obj) = msg.as_object() else {
        *emitted = true;
        StdoutWriter::emit_mcp_error(&JsonValue::Null, -32600, "Invalid Request", framed);
        return;
    };

    let req_id = obj.get("id").cloned().unwrap_or(JsonValue::Null);
    let Some(method) = obj.get("method").and_then(JsonValue::as_str) else {
        *emitted = true;
        StdoutWriter::emit_mcp_error(&req_id, -32600, "Invalid Request", framed);
        return;
    };

    let is_notification = matches!(obj.get("id"), None | Some(JsonValue::Null));
    if is_notification {
        return;
    }

    match method {
        "initialize" => {
            let mut init_note = None;
            if !*initialized {
                match resolve_workspace_root_detailed(obj.get("params"), session_cwd) {
                    WorkspaceRootResolution::Adopted(root) => *session_cwd = root,
                    WorkspaceRootResolution::LaunchDisabledWithOverride {
                        launch_root,
                        requested,
                    } => {
                        init_note = Some(format!(
                            "Note: launch_cwd ({}) has aice.config.json with \"enabled\": false, blocking workspaceFolders/rootUri override ({requested}); run 'aice enable' or launch your IDE in the target repo.",
                            launch_root.display()
                        ));
                        *session_block = Some(format!(
                            "AICE is disabled in launch_cwd ({}) via aice.config.json (\"enabled\": false), so explicit workspaceFolders/rootUri override ({requested}) is blocked. Run 'aice enable' or launch your IDE in the target repo.",
                            launch_root.display()
                        ));
                    }
                    WorkspaceRootResolution::ExplicitTargetDisabled { target_root } => {
                        init_note = Some(format!(
                            "Note: requested workspace root ({}) has aice.config.json with \"enabled\": false; run 'aice enable' in that repo.",
                            target_root.display()
                        ));
                        *session_block = Some(format!(
                            "AICE is disabled for requested workspace root ({}) via aice.config.json (\"enabled\": false). Run 'aice enable' in that repo or use native tools.",
                            target_root.display()
                        ));
                    }
                    WorkspaceRootResolution::KeepLaunch => {}
                }
                *initialized = true;
            }
            let result = build_initialize_result_with_note(obj.get("params"), init_note.as_deref());
            *emitted = true;
            StdoutWriter::emit_mcp_result(&req_id, &result, framed);
        }
        "ping" => {
            *emitted = true;
            StdoutWriter::emit_mcp_result(
                &req_id,
                &JsonValue::Object(BTreeMap::new()),
                framed,
            );
        }
        "tools/list" => {
            let list = build_tools_list_result();
            *emitted = true;
            StdoutWriter::emit_mcp_result(&req_id, &list, framed);
        }
        "tools/call" => {
            *emitted = true;
            dispatch_tools_call(
                obj.get("params"),
                &req_id,
                session_cwd,
                session_block.as_deref(),
                framed,
            );
        }
        other => {
            *emitted = true;
            StdoutWriter::emit_mcp_error(
                &req_id,
                -32601,
                &format!("Method not found: {other}"),
                framed,
            );
        }
    }
}

fn dispatch_tools_call(
    params: Option<&JsonValue>,
    id: &JsonValue,
    cwd: &Path,
    session_block: Option<&str>,
    framed: bool,
) {
    let Some(pmap) = params.and_then(JsonValue::as_object) else {
        StdoutWriter::emit_mcp_error(id, -32602, "Invalid params: expected object", framed);
        return;
    };

    let Some(tool_name) = pmap.get("name").and_then(JsonValue::as_str) else {
        StdoutWriter::emit_mcp_error(id, -32602, "Invalid params: missing tool name", framed);
        return;
    };

    if !is_supported_mcp_tool(tool_name) {
        StdoutWriter::emit_mcp_error(id, -32602, &format!("Unknown tool: {tool_name}"), framed);
        return;
    }

    let empty_map = BTreeMap::new();
    let parsed_str_args;
    let args = match pmap.get("arguments") {
        None | Some(JsonValue::Null) => &empty_map,
        Some(JsonValue::Object(m)) => m,
        Some(JsonValue::String(raw)) => {
            let trimmed = raw.trim_start_matches('\u{FEFF}').trim();
            if trimmed.is_empty() {
                &empty_map
            } else if let Ok(JsonValue::Object(m)) = parse_json(trimmed) {
                parsed_str_args = m;
                &parsed_str_args
            } else {
                StdoutWriter::emit_mcp_error(
                    id,
                    -32602,
                    "Invalid params: arguments must be an object",
                    framed,
                );
                return;
            }
        }
        Some(_) => {
            StdoutWriter::emit_mcp_error(
                id,
                -32602,
                "Invalid params: arguments must be an object",
                framed,
            );
            return;
        }
    };

    if let Some(reason) = session_block {
        StdoutWriter::emit_mcp_tool_error(id, reason, framed);
        return;
    }

    let res = match tool_name {
        "aice_read" => handle_read(args, id, cwd, framed),
        "aice_splice" => handle_write(args, id, cwd, framed),
        _ => Err((-32602, format!("Unknown tool: {tool_name}"))),
    };
    if let Err((code, msg)) = res {
        StdoutWriter::emit_mcp_error(id, code, &msg, framed);
    }
}
