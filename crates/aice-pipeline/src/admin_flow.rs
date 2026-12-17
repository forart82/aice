use aice_governance::{
    AdminAction, AdminGoverned, AdminOp, AgentSetupOptions, HookMode, SupportedAgentId,
    format_agents_status_table, get_agents_status, project_status, remove_agents,
    set_project_enabled, set_project_enabled_with_opts, setup_agents_with_hook,
    write_mcp_schema_files,
};
use aice_telemetry::TelemetryOpKind;

use crate::admin_telemetry;
use crate::state::{Executed, PipelineError, PipelineResult};

pub(crate) fn run(
    governed: &AdminGoverned,
    op: &AdminOp,
) -> Result<PipelineResult<Executed>, PipelineError> {
    match &op.action {
        AdminAction::Version => Ok(seal_simple(
            governed,
            format!("{}\n", env!("CARGO_PKG_VERSION")),
            String::new(),
            0,
        )),
        AdminAction::Help => Ok(seal_simple(
            governed,
            crate::help_text::render_help(),
            String::new(),
            0,
        )),
        AdminAction::HelpTopic(cmd) => Ok(seal_simple(
            governed,
            crate::help_text::render_subcommand_help(cmd),
            String::new(),
            0,
        )),
        AdminAction::Enable {
            dir,
            mode,
            force,
            create_claude_md,
            json,
        } => {
            let (mut report, mut sync) =
                set_project_enabled_with_opts(dir, true, *mode, *force, *create_claude_md)
                    .map_err(PipelineError::Execution)?;
            if let Some(idiom_sync) = crate::idiom_support::sync_pinned_idioms_for_enable(
                &report.project_root,
                report.mode,
                *force,
                *create_claude_md,
            ) {
                report = report.with_sync(&idiom_sync);
                sync = idiom_sync;
            }
            let out = if *json {
                report.to_json_string()
            } else {
                format!(
                    "✔ AICE ENABLED (\"enabled\": true, \"mode\": \"{}\") in aice.config.json\n",
                    report.mode.as_str()
                )
            };
            let err = sync
                .skipped_reason
                .map(|r| format!("warning: {r}\n"))
                .unwrap_or_default();
            Ok(seal_simple(governed, out, err, 0))
        }
        AdminAction::Disable { dir, json } => {
            let (report, _) =
                set_project_enabled(dir, false, false).map_err(PipelineError::Execution)?;
            let out = if *json {
                report.to_json_string()
            } else {
                "✔ AICE DISABLED (\"enabled\": false) in aice.config.json\n".to_string()
            };
            Ok(seal_simple(governed, out, String::new(), 0))
        }
        AdminAction::Config {
            dir,
            enable,
            disable,
            force,
            json,
        } => run_config(governed, dir, *enable, *disable, *force, *json),
        AdminAction::Agents {
            action,
            agent,
            all,
            global_rules,
            global_rules_explicit,
            hook,
            json,
        } => run_agents(
            governed,
            action,
            AgentSetupOptions {
                home_dir: None,
                all: *all,
                agent: agent.clone(),
                global_rules: *global_rules,
                global_rules_explicit: *global_rules_explicit,
            },
            *hook,
            *json,
        ),
        AdminAction::Gain { .. } | AdminAction::Analyze { .. } => {
            admin_telemetry::run_telemetry_admin(governed, op)
        }
        AdminAction::Mcp { generate_schemas } => match generate_schemas {
            Some(dir) => {
                let files = crate::mcp_schemas::render_mcp_schema_files();
                let refs: Vec<(&str, &str)> =
                    files.iter().map(|(n, c)| (*n, c.as_str())).collect();
                write_mcp_schema_files(dir, &refs).map_err(PipelineError::Execution)?;
                let out = format!(
                    "✔ Generated 2 MCP tool schema files and instructions.md in {}\n",
                    dir.display()
                );
                Ok(seal_simple(governed, out, String::new(), 0))
            }
            None => Ok(seal_simple(
                governed,
                "mcp: stdio server (tools: aice_read, aice_splice)\n".to_string(),
                String::new(),
                0,
            )),
        },
        AdminAction::Benchmark { json, markdown } => {
            crate::benchmark_flow::run_benchmark(governed, *json, *markdown)
        }
    }
}

fn run_config(
    governed: &AdminGoverned,
    dir: &std::path::Path,
    enable: bool,
    disable: bool,
    force: bool,
    json: bool,
) -> Result<PipelineResult<Executed>, PipelineError> {
    if enable && disable {
        return Err(PipelineError::Execution(
            "Cannot combine --enable and --disable".to_string(),
        ));
    }
    let mut err = String::new();
    let report = if enable {
        let (mut rep, mut sync) =
            set_project_enabled(dir, true, force).map_err(PipelineError::Execution)?;
        if let Some(idiom_sync) = crate::idiom_support::sync_pinned_idioms_for_enable(
            &rep.project_root,
            rep.mode,
            force,
            false,
        ) {
            rep = rep.with_sync(&idiom_sync);
            sync = idiom_sync;
        }
        if let Some(reason) = sync.skipped_reason {
            err = format!("warning: {reason}\n");
        }
        rep
    } else if disable {
        set_project_enabled(dir, false, false)
            .map_err(PipelineError::Execution)?
            .0
    } else {
        project_status(dir).map_err(PipelineError::Execution)?
    };
    let out = if json {
        report.to_json_string()
    } else {
        report.format_status_text()
    };
    Ok(seal_simple(governed, out, err, 0))
}

fn run_agents(
    governed: &AdminGoverned,
    action: &str,
    opts: AgentSetupOptions,
    hook: Option<HookMode>,
    json: bool,
) -> Result<PipelineResult<Executed>, PipelineError> {
    if let Some(name) = opts.agent.as_deref()
        && SupportedAgentId::parse(name).is_none()
    {
        return Err(PipelineError::Execution(format!(
            "unknown agent '{name}'. Supported: claude, agy, gemini, codex, opencode, aider, goose, cursor"
        )));
    }
    let res = match action.trim().to_ascii_lowercase().as_str() {
        "status" | "list" => get_agents_status(&opts),
        "setup" | "install" => setup_agents_with_hook(&opts, hook),
        "remove" | "uninstall" => remove_agents(&opts),
        other => {
            return Err(PipelineError::Execution(format!(
                "unknown agents action '{other}'. Expected: status, setup, remove"
            )));
        }
    };
    let out = if json {
        res.to_json_string()
    } else {
        format!("{}\n", format_agents_status_table(&res))
    };
    let exit_code = if res.agents.iter().any(|a| a.error.is_some()) { 1 } else { 0 };
    Ok(seal_simple(governed, out, String::new(), exit_code))
}

pub(crate) fn seal_simple(
    governed: &AdminGoverned,
    stdout_payload: String,
    stderr_payload: String,
    exit_code: i32,
) -> PipelineResult<Executed> {
    PipelineResult::seal_admin_with_stderr(
        governed,
        TelemetryOpKind::Admin,
        "<admin>".to_string(),
        String::new(),
        stdout_payload,
        stderr_payload,
        exit_code,
        false,
        false,
    )
}
