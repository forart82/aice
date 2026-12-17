use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use aice_governance::{
    HookMode, HookRunOptions, evaluate_hook_stdin, format_hook_output_json,
};
use aice_telemetry::{RoutingEvent, record_hook_routing_event};

use crate::writer::StdoutWriter;

const MAX_HOOK_STDIN_BYTES: u64 = 4 * 1024 * 1024;

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_force_agy(agent_hint: Option<&str>) -> Option<bool> {
    let raw = agent_hint?.trim().to_ascii_lowercase();
    match raw.as_str() {
        "agy" | "gemini" => Some(true),
        "claude" => Some(false),
        _ => None,
    }
}

pub fn run_hook_from_str(
    raw_stdin: &str,
    cwd: &Path,
    mode: HookMode,
    agent_hint: Option<&str>,
) -> String {
    let opts = HookRunOptions {
        mode,
        force_agy: parse_force_agy(agent_hint),
    };
    let outcome = evaluate_hook_stdin(raw_stdin, cwd, &opts);
    if let Some(rec) = &outcome.routing {
        let root_str = rec.project_root.display().to_string();
        let project_name = rec
            .project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let env_agy = std::env::var("ANTIGRAVITY_CONVERSATION_ID").is_ok_and(|v| !v.trim().is_empty())
            || std::env::var("GEMINI_CLI").is_ok_and(|v| !v.trim().is_empty());
        let agent = if rec.is_agy || env_agy { "agy" } else { "claude" }.to_string();
        let evt = RoutingEvent {
            timestamp_ms: current_epoch_ms(),
            project_root: root_str,
            project_name,
            agent,
            tool: rec.tool.clone(),
            target: rec.target.clone(),
            routing: rec.routing.to_string(),
            reason: rec.reason.to_string(),
            voluntary: false,
            surface: "hook".to_string(),
        };
        let _ = record_hook_routing_event(&evt);
    }
    format_hook_output_json(&outcome)
}

pub fn run_agents_hook(cwd: &Path, mode: HookMode, agent_hint: Option<&str>) -> i32 {
    let mut raw = String::new();
    let _ = std::io::stdin()
        .take(MAX_HOOK_STDIN_BYTES)
        .read_to_string(&mut raw);
    let out = run_hook_from_str(&raw, cwd, mode, agent_hint);
    StdoutWriter::emit_hook_json(&out)
}
