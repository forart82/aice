use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use aice_governance::{
    AdminAction, AdminGoverned, AdminOp, HookMode, HookRunOptions, OutputSurface, PipelineRequest,
    authorize_admin, evaluate_hook_stdin, format_hook_output_json,
};
use aice_telemetry::{RoutingEvent, TelemetryOpKind, record_hook_routing_event};

use crate::executor::{DefaultPipelineExecutor, PipelineExecutor};
use crate::seal::meter_and_seal;
use crate::state::{Executed, PipelineError, PipelineResult};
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

pub(crate) fn execute_hook_with_stdin(
    governed: &AdminGoverned,
    cwd: &Path,
    mode: HookMode,
    agent_hint: Option<&str>,
    raw_stdin: &str,
) -> PipelineResult<Executed> {
    let mut out = run_hook_from_str(raw_stdin, cwd, mode, agent_hint);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    PipelineResult::seal_admin_with_stderr(
        governed,
        TelemetryOpKind::Admin,
        "<hook>".to_string(),
        String::new(),
        out,
        String::new(),
        0,
        false,
        false,
    )
}

pub(crate) fn execute_hook(
    governed: &AdminGoverned,
    cwd: &Path,
    mode: HookMode,
    agent_hint: Option<&str>,
) -> PipelineResult<Executed> {
    let mut raw = String::new();
    let _ = std::io::stdin()
        .take(MAX_HOOK_STDIN_BYTES)
        .read_to_string(&mut raw);
    execute_hook_with_stdin(governed, cwd, mode, agent_hint, &raw)
}

pub fn execute_hook_from_str(
    req: PipelineRequest<AdminGoverned, AdminOp>,
    raw_stdin: &str,
) -> Result<PipelineResult<Executed>, PipelineError> {
    match req.op().action {
        AdminAction::Hook { mode, ref agent } => Ok(execute_hook_with_stdin(
            req.state(),
            req.cwd(),
            mode,
            agent.as_deref(),
            raw_stdin,
        )),
        _ => Err(PipelineError::Execution(
            "execute_hook_from_str requires AdminAction::Hook".to_string(),
        )),
    }
}

pub fn run_agents_hook(cwd: &Path, mode: HookMode, agent_hint: Option<&str>) -> i32 {
    let req = PipelineRequest::new(
        AdminOp {
            action: AdminAction::Hook {
                mode,
                agent: agent_hint.map(str::to_string),
            },
        },
        cwd.to_path_buf(),
        OutputSurface::Cli,
    );
    let Ok(gov) = authorize_admin(req) else {
        return 1;
    };
    match DefaultPipelineExecutor.execute_admin(gov) {
        Ok(res) => StdoutWriter::emit(meter_and_seal(res)),
        Err(_) => 1,
    }
}
