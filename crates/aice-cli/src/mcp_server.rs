use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{AdminAction, AdminOp, JsonValue, find_project_root, parse_json};
use aice_pipeline::{StdoutWriter, format_pinned_idioms_for_mcp};

use crate::cmd_admin::run_admin;
use crate::mcp_framing::{FrameEvent, McpFrameReader};
use crate::mcp_map_read::handle_read_with_session;
use crate::mcp_map_write::handle_write;
use crate::mcp_roots::{
    McpSessionState, apply_roots_list_result, record_mcp_error, resolve_call_cwd,
    send_roots_list_request,
};
use crate::mcp_schemas::{
    WorkspaceRootsResolution, build_initialize_result_with_note_and_idioms,
    build_tools_list_result, resolve_workspace_roots_detailed,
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
    let mut state = McpSessionState::new(cwd);

    loop {
        match reader.next_frame() {
            Ok(None) => break,
            Ok(Some(FrameEvent::ParseError)) => {
                record_mcp_error(state.default_cwd(), "mcp", "<mcp>", "Parse error");
                StdoutWriter::emit_mcp_error(
                    &JsonValue::Null,
                    -32700,
                    "Parse error",
                    reader.is_framed(),
                );
            }
            Ok(Some(FrameEvent::Message(msg))) => {
                let framed = reader.is_framed();
                let is_notif = msg.as_object().is_some_and(|o| {
                    o.get("method").and_then(JsonValue::as_str).is_some()
                        && matches!(o.get("id"), None | Some(JsonValue::Null))
                });
                let mut emitted = false;
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handle_message(&msg, &mut state, framed, &mut emitted);
                }));
                if res.is_err() && !is_notif && !emitted {
                    let req_id = msg
                        .as_object()
                        .and_then(|o| o.get("id"))
                        .cloned()
                        .unwrap_or(JsonValue::Null);
                    record_mcp_error(
                        state.default_cwd(),
                        "mcp",
                        "<mcp>",
                        "Internal error while handling MCP request",
                    );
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

fn handle_message(msg: &JsonValue, state: &mut McpSessionState, framed: bool, emitted: &mut bool) {
    let Some(obj) = msg.as_object() else {
        *emitted = true;
        record_mcp_error(state.default_cwd(), "mcp", "<mcp>", "Invalid Request");
        StdoutWriter::emit_mcp_error(&JsonValue::Null, -32600, "Invalid Request", framed);
        return;
    };

    let req_id = obj.get("id").cloned().unwrap_or(JsonValue::Null);
    if obj.get("method").is_none() && (obj.contains_key("result") || obj.contains_key("error")) {
        if let Some(pending) = state.pending_roots_req_id
            && req_id.as_i64() == Some(pending)
        {
            state.pending_roots_req_id = None;
            if let Some(result_val) = obj.get("result") {
                apply_roots_list_result(state, result_val);
            }
        }
        return;
    }

    let Some(method) = obj.get("method").and_then(JsonValue::as_str) else {
        *emitted = true;
        record_mcp_error(state.default_cwd(), "mcp", "<mcp>", "Invalid Request");
        StdoutWriter::emit_mcp_error(&req_id, -32600, "Invalid Request", framed);
        return;
    };

    if matches!(obj.get("id"), None | Some(JsonValue::Null)) {
        let should_query_roots = state.client_supports_roots
            && ((matches!(method, "notifications/initialized" | "initialized")
                && state.pending_roots_req_id.is_none())
                || method == "notifications/roots/list_changed");
        if should_query_roots {
            send_roots_list_request(state, framed);
        }
        return;
    }

    match method {
        "initialize" => {
            let mut init_note = None;
            if !state.initialized {
                state.client_supports_roots = obj
                    .get("params")
                    .and_then(JsonValue::as_object)
                    .and_then(|p| p.get("capabilities"))
                    .and_then(JsonValue::as_object)
                    .and_then(|c| c.get("roots"))
                    .is_some_and(|r| !matches!(r, JsonValue::Null | JsonValue::Bool(false)));
                match resolve_workspace_roots_detailed(obj.get("params"), &state.launch_cwd) {
                    WorkspaceRootsResolution::Adopted(roots) => state.session_roots = roots,
                    WorkspaceRootsResolution::LaunchDisabledWithOverride { launch_root, requested } => {
                        init_note = Some(format!(
                            "Note: launch_cwd ({}) has \"enabled\": false for relative calls ({requested}); pass explicit enabled paths or run 'aice enable'.",
                            launch_root.display()
                        ));
                    }
                    WorkspaceRootsResolution::ExplicitTargetDisabled { target_root } => {
                        state.disabled_default_root = Some(target_root.clone());
                        init_note = Some(format!(
                            "Note: requested workspace root ({}) has \"enabled\": false; run 'aice enable' in that repo.",
                            target_root.display()
                        ));
                    }
                    WorkspaceRootsResolution::KeepLaunch => {}
                }
                state.initialized = true;
            }
            let idioms_table =
                format_pinned_idioms_for_mcp(&find_project_root(state.default_cwd()));
            let result = build_initialize_result_with_note_and_idioms(
                obj.get("params"),
                init_note.as_deref(),
                idioms_table.as_deref(),
            );
            *emitted = true;
            StdoutWriter::emit_mcp_result(&req_id, &result, framed);
        }
        "ping" => {
            *emitted = true;
            StdoutWriter::emit_mcp_result(&req_id, &JsonValue::Object(BTreeMap::new()), framed);
        }
        "tools/list" => {
            *emitted = true;
            StdoutWriter::emit_mcp_result(&req_id, &build_tools_list_result(), framed);
        }
        "tools/call" => {
            *emitted = true;
            dispatch_tools_call(obj.get("params"), &req_id, state, framed);
        }
        "server/discover" => {
            *emitted = true;
            StdoutWriter::emit_mcp_error(&req_id, -32601, "Method not found: server/discover", framed);
        }
        other => {
            *emitted = true;
            let msg = format!("Method not found: {other}");
            record_mcp_error(state.default_cwd(), "mcp", "<mcp>", &msg);
            StdoutWriter::emit_mcp_error(&req_id, -32601, &msg, framed);
        }
    }
}

fn dispatch_tools_call(
    params: Option<&JsonValue>,
    id: &JsonValue,
    state: &mut McpSessionState,
    framed: bool,
) {
    let err_cwd = state.default_cwd();
    let Some(pmap) = params.and_then(JsonValue::as_object) else {
        let msg = "Invalid params: expected object";
        record_mcp_error(err_cwd, "mcp", "<mcp>", msg);
        StdoutWriter::emit_mcp_error(id, -32602, msg, framed);
        return;
    };
    let Some(tool_name) = pmap.get("name").and_then(JsonValue::as_str) else {
        let msg = "Invalid params: missing tool name";
        record_mcp_error(err_cwd, "mcp", "<mcp>", msg);
        StdoutWriter::emit_mcp_error(id, -32602, msg, framed);
        return;
    };
    if !is_supported_mcp_tool(tool_name) {
        let msg = format!("Unknown tool: {tool_name}");
        record_mcp_error(err_cwd, "mcp", "<mcp>", &msg);
        StdoutWriter::emit_mcp_error(id, -32602, &msg, framed);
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
                let msg = "Invalid params: arguments must be an object";
                record_mcp_error(err_cwd, tool_name, "<mcp>", msg);
                StdoutWriter::emit_mcp_error(id, -32602, msg, framed);
                return;
            }
        }
        Some(_) => {
            let msg = "Invalid params: arguments must be an object";
            record_mcp_error(err_cwd, tool_name, "<mcp>", msg);
            StdoutWriter::emit_mcp_error(id, -32602, msg, framed);
            return;
        }
    };

    let call_cwd = match resolve_call_cwd(
        tool_name,
        args,
        &state.launch_cwd,
        &state.session_roots,
        state.disabled_default_root.as_deref(),
    ) {
        Ok(p) => p,
        Err(msg) => {
            let op = if tool_name == "aice_splice" { "splice" } else { "read" };
            record_mcp_error(state.default_cwd(), op, "<mcp>", &msg);
            StdoutWriter::emit_mcp_error(id, -32602, &msg, framed);
            return;
        }
    };
    let res = match tool_name {
        "aice_read" => handle_read_with_session(args, id, &call_cwd, framed, Some(&mut state.seen_idioms)),
        "aice_splice" => handle_write(args, id, &call_cwd, framed),
        _ => Err((-32602, format!("Unknown tool: {tool_name}"))),
    };
    if let Err((code, msg)) = res {
        let op = if tool_name == "aice_splice" { "splice" } else { "read" };
        record_mcp_error(&call_cwd, op, "<mcp>", &msg);
        StdoutWriter::emit_mcp_error(id, code, &msg, framed);
    }
}
