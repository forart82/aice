use std::path::{Path, PathBuf};

use aice_governance::rules_markdown::extract_version_from_markdown;
use aice_governance::{
    AdminAction, AdminOp, AgentSetupOptions, OutputSurface, PipelineRequest, authorize_admin,
    escape_json_str, find_project_root, get_agents_status, load_config_checked,
};
use aice_pipeline::{StdoutWriter, seal_verify_output};
use aice_telemetry::{RoutingHealthSummary, check_routing_ledger_health, with_suppressed_telemetry};

use crate::cli::CliParseError;
pub use crate::cmd_doctor_checks::{
    check_binary_path_with, scan_path_for_aice, validate_mcp_smoke_responses,
};
use crate::cmd_doctor_checks::{check_mcp_smoke, check_workspace_config};
use crate::cmd_doctor_hooks::{check_telemetry_ledger, inspect_wired_hook_warnings};

pub(crate) const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorOp {
    pub json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    pub id: &'static str,
    pub name: &'static str,
    pub status: CheckStatus,
    pub summary: String,
    pub details: Vec<String>,
    pub fix: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DoctorReport {
    pub version: String,
    pub workspace_root: PathBuf,
    pub checks: Vec<DoctorCheck>,
    pub routing: RoutingHealthSummary,
    pub pass_count: usize,
    pub warn_count: usize,
    pub fail_count: usize,
    pub exit_code: i32,
}

pub(crate) fn make_check(
    id: &'static str,
    name: &'static str,
    status: CheckStatus,
    summary: String,
    details: Vec<String>,
    fix: Option<&str>,
) -> DoctorCheck {
    DoctorCheck { id, name, status, summary, details, fix: fix.map(str::to_string) }
}

pub(crate) fn parse_doctor_args(args: &[String]) -> Result<DoctorOp, CliParseError> {
    let (mut json, mut past_dd) = (false, false);
    for arg in args {
        if !past_dd && arg == "--" {
            past_dd = true;
        } else if !past_dd && arg == "--json" {
            json = true;
        } else if !past_dd && arg.starts_with('-') {
            return Err(CliParseError::Message(format!("unknown option '{arg}' for 'doctor'")));
        } else {
            return Err(CliParseError::Message(format!("unexpected argument '{arg}' for 'doctor'")));
        }
    }
    Ok(DoctorOp { json })
}

pub(crate) fn run_doctor(op: DoctorOp, cwd: &Path) -> i32 {
    let report = collect_doctor_report(cwd);
    let rendered = if op.json { render_doctor_json(&report) } else { render_doctor_text(&report) };
    let req = PipelineRequest::new(AdminOp { action: AdminAction::Version }, cwd.to_path_buf(), OutputSurface::Cli);
    let Ok(gov) = authorize_admin(req) else { return 1; };
    let sealed = with_suppressed_telemetry(|| {
        seal_verify_output(gov.state(), "<doctor>", "", rendered, String::new(), report.exit_code)
    });
    StdoutWriter::emit(sealed)
}

pub fn collect_doctor_report(cwd: &Path) -> DoctorReport {
    let root = find_project_root(cwd);
    let path_var = std::env::var_os("PATH");
    let cur_exe = std::env::current_exe().ok();
    let routing = check_routing_ledger_health();
    let checks = vec![
        check_binary_path_with(path_var.as_deref(), cur_exe.as_deref()),
        check_mcp_smoke(),
        check_workspace_config(cwd, &root),
        check_agents_rules(&root),
        check_agent_setup(),
        check_telemetry_ledger(&routing),
    ];
    let pass_count = checks.iter().filter(|c| c.status == CheckStatus::Pass).count();
    let warn_count = checks.iter().filter(|c| c.status == CheckStatus::Warn).count();
    let fail_count = checks.iter().filter(|c| c.status == CheckStatus::Fail).count();
    DoctorReport {
        version: CURRENT_VERSION.to_string(),
        workspace_root: root,
        checks,
        routing,
        pass_count,
        warn_count,
        fail_count,
        exit_code: i32::from(fail_count > 0),
    }
}

fn check_agents_rules(root: &Path) -> DoctorCheck {
    let (id, name) = ("agents_rules", "AGENTS.md rules sync");
    let p = root.join("AGENTS.md");
    let disabled = load_config_checked(root).is_ok_and(|c| !c.enabled);
    if !p.is_file() {
        if disabled {
            return make_check(id, name, CheckStatus::Pass, "AICE disabled in workspace; AGENTS.md omitted cleanly".into(), Vec::new(), None);
        }
        return make_check(id, name, CheckStatus::Warn, "AGENTS.md missing in workspace root".into(), Vec::new(), Some("aice enable"));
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

fn check_agent_setup() -> DoctorCheck {
    let (id, name) = ("agent_setup", "Agent setup health");
    let res = get_agents_status(&AgentSetupOptions::default());
    let detected: Vec<&str> = res.agents.iter().filter(|a| a.binary_detected).map(|a| a.id.as_str()).collect();
    let configured = res.agents.iter().filter(|a| a.mcp_configured).count();
    let hooks: Vec<String> = res.agents.iter().filter_map(|a| a.hook_mode.map(|m| format!("{}={}", a.id.as_str(), m.as_str()))).collect();
    let hook_note = if hooks.is_empty() { "hooks: off".to_string() } else { format!("hooks: {}", hooks.join(", ")) };
    let unconf: Vec<&str> = res.agents.iter().filter(|a| a.binary_detected && !a.mcp_configured).map(|a| a.id.as_str()).collect();
    let stale: Vec<&str> = res.agents.iter().filter(|a| a.prompt_configured && a.rules_up_to_date == Some(false)).map(|a| a.id.as_str()).collect();
    let hook_warns = inspect_wired_hook_warnings(&res);
    let mut warn_parts = Vec::new();
    let mut details = Vec::new();
    let mut fixes = Vec::new();
    if !unconf.is_empty() {
        warn_parts.push(format!("unconfigured FOUND: {}", unconf.join(", ")));
        details.extend(unconf.iter().map(|s| (*s).to_string()));
        fixes.push("aice agents setup");
    }
    if !stale.is_empty() {
        warn_parts.push(format!("outdated rules: {}", stale.join(", ")));
        details.extend(stale.iter().map(|s| format!("outdated rules: {s}")));
        if !fixes.contains(&"aice agents setup") {
            fixes.push("aice agents setup");
        }
    }
    if !hook_warns.is_empty() {
        warn_parts.extend(hook_warns.iter().cloned());
        details.extend(hook_warns);
        fixes.push("aice agents setup --hook=active");
    }
    if !warn_parts.is_empty() {
        return make_check(
            id,
            name,
            CheckStatus::Warn,
            format!("detected {} agent(s), configured {configured}, {hook_note}; {}", detected.len(), warn_parts.join("; ")),
            details,
            Some(&fixes.join(" && ")),
        );
    }
    make_check(id, name, CheckStatus::Pass, format!("detected {} agent(s), configured {configured}, {hook_note} (all detected agents ready)", detected.len()), detected.into_iter().map(str::to_string).collect(), None)
}

fn render_doctor_text(r: &DoctorReport) -> String {
    let mut out = format!(
        "aice doctor (v{}) - Pre-flight diagnostics\nWorkspace: {}\n\n",
        r.version,
        r.workspace_root.display()
    );
    for c in &r.checks {
        out.push_str(&format!("  [{}] {}: {}\n", c.status.as_str(), c.name, c.summary));
        for d in &c.details {
            out.push_str(&format!("         - {d}\n"));
        }
        if let Some(fix) = &c.fix {
            out.push_str(&format!("         fix: {fix}\n"));
        }
    }
    let rs = &r.routing.stats;
    out.push_str(&format!(
        "\nRouting: direct={} ({:.1}%) | hook_routed={} | hook_blocked={} ({:.1}% non-voluntary) | fallback={} ({:.1}%)\n",
        rs.direct_ops, rs.direct_pct, rs.hook_routed_ops, rs.hook_blocked_ops, rs.non_voluntary_pct, rs.fallback_ops, rs.fallback_pct
    ));
    out.push_str(&format!(
        "Summary: {} PASS, {} WARN, {} FAIL (exit {})\n",
        r.pass_count, r.warn_count, r.fail_count, r.exit_code
    ));
    out
}

fn render_doctor_json(r: &DoctorReport) -> String {
    let overall = if r.fail_count > 0 { "FAIL" } else if r.warn_count > 0 { "WARN" } else { "PASS" };
    let mut out = String::from("{\n  \"version\": ");
    escape_json_str(&r.version, &mut out);
    out.push_str(",\n  \"workspaceRoot\": ");
    escape_json_str(&r.workspace_root.display().to_string(), &mut out);
    out.push_str(&format!(
        ",\n  \"status\": \"{overall}\",\n  \"exitCode\": {},\n  \"summary\": {{\"pass\": {}, \"warn\": {}, \"fail\": {}, \"total\": {}}},",
        r.exit_code, r.pass_count, r.warn_count, r.fail_count, r.checks.len()
    ));
    let rs = &r.routing.stats;
    out.push_str("\n  \"routingLedger\": {\"path\": ");
    escape_json_str(&r.routing.routing_path.display().to_string(), &mut out);
    out.push_str(&format!(
        ", \"exists\": {}, \"readable\": {}, \"writable\": {}, \"eventCount\": {}}},",
        r.routing.exists, r.routing.readable, r.routing.writable, r.routing.event_count
    ));
    out.push_str(&format!(
        "\n  \"routingStats\": {{\"directOps\": {}, \"hookRoutedOps\": {}, \"hookBlockedOps\": {}, \"fallbackOps\": {}, \"directPct\": {:.1}, \"nonVoluntaryPct\": {:.1}, \"fallbackPct\": {:.1}}},",
        rs.direct_ops, rs.hook_routed_ops, rs.hook_blocked_ops, rs.fallback_ops, rs.direct_pct, rs.non_voluntary_pct, rs.fallback_pct
    ));
    out.push_str("\n  \"checks\": [");
    for (i, c) in r.checks.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("\n    {\"id\": ");
        escape_json_str(c.id, &mut out);
        out.push_str(", \"name\": ");
        escape_json_str(c.name, &mut out);
        out.push_str(&format!(", \"status\": \"{}\", \"summary\": ", c.status.as_str()));
        escape_json_str(&c.summary, &mut out);
        out.push_str(", \"details\": [");
        for (j, d) in c.details.iter().enumerate() {
            if j > 0 {
                out.push_str(", ");
            }
            escape_json_str(d, &mut out);
        }
        out.push_str("], \"fix\": ");
        match &c.fix {
            Some(f) => escape_json_str(f, &mut out),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push_str("\n  ]\n}\n");
    out
}
