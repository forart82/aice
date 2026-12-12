use std::path::{Path, PathBuf};

use aice_governance::rules_markdown::extract_version_from_markdown;
use aice_governance::{AgentSetupOptions, escape_json_str, find_project_root, get_agents_status};
use aice_pipeline::{StdoutWriter, seal_verify_output};
use aice_telemetry::{ledger::resolve_gains_path, load_telemetry_events, with_suppressed_telemetry};

use crate::cli::CliParseError;
pub use crate::cmd_doctor_checks::{
    check_binary_path_with, scan_path_for_aice, validate_mcp_smoke_responses,
};
use crate::cmd_doctor_checks::{check_mcp_smoke, check_workspace_config};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    pub version: String,
    pub workspace_root: PathBuf,
    pub checks: Vec<DoctorCheck>,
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

pub fn parse_doctor_args(args: &[String]) -> Result<DoctorOp, CliParseError> {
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

pub fn run_doctor(op: DoctorOp, cwd: &Path) -> i32 {
    let report = collect_doctor_report(cwd);
    let rendered = if op.json { render_doctor_json(&report) } else { render_doctor_text(&report) };
    let sealed = with_suppressed_telemetry(|| {
        seal_verify_output(&report.workspace_root, "<doctor>", "", rendered, String::new(), report.exit_code)
    });
    StdoutWriter::emit(sealed)
}

pub fn collect_doctor_report(cwd: &Path) -> DoctorReport {
    let root = find_project_root(cwd);
    let path_var = std::env::var_os("PATH");
    let cur_exe = std::env::current_exe().ok();
    let checks = vec![
        check_binary_path_with(path_var.as_deref(), cur_exe.as_deref()),
        check_mcp_smoke(),
        check_workspace_config(cwd, &root),
        check_agents_rules(&root),
        check_agent_setup(),
        check_telemetry_ledger(),
    ];
    let pass_count = checks.iter().filter(|c| c.status == CheckStatus::Pass).count();
    let warn_count = checks.iter().filter(|c| c.status == CheckStatus::Warn).count();
    let fail_count = checks.iter().filter(|c| c.status == CheckStatus::Fail).count();
    DoctorReport {
        version: CURRENT_VERSION.to_string(),
        workspace_root: root,
        checks,
        pass_count,
        warn_count,
        fail_count,
        exit_code: i32::from(fail_count > 0),
    }
}

fn check_agents_rules(root: &Path) -> DoctorCheck {
    let (id, name) = ("agents_rules", "AGENTS.md rules sync");
    let p = root.join("AGENTS.md");
    if !p.is_file() {
        return make_check(id, name, CheckStatus::Warn, "AGENTS.md missing in workspace root".into(), Vec::new(), Some("aice enable"));
    }
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return make_check(id, name, CheckStatus::Warn, format!("cannot read {}", p.display()), Vec::new(), Some("aice enable"));
    };
    match extract_version_from_markdown(&raw) {
        Some(v) if v == CURRENT_VERSION => make_check(id, name, CheckStatus::Pass, format!("AGENTS.md synced (AICE:START v{v})"), Vec::new(), None),
        Some(v) => make_check(id, name, CheckStatus::Warn, format!("AGENTS.md directive stale (found v{v}, expected v{CURRENT_VERSION})"), Vec::new(), Some("aice enable")),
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
    if !unconf.is_empty() {
        return make_check(id, name, CheckStatus::Warn, format!("detected {} agent(s), configured {configured}, {hook_note}; unconfigured FOUND: {}", detected.len(), unconf.join(", ")), unconf.into_iter().map(str::to_string).collect(), Some("aice agents setup"));
    }
    if !stale.is_empty() {
        return make_check(id, name, CheckStatus::Warn, format!("detected {} agent(s), configured {configured}, {hook_note}; outdated rules: {}", detected.len(), stale.join(", ")), stale.into_iter().map(str::to_string).collect(), Some("aice agents setup"));
    }
    make_check(id, name, CheckStatus::Pass, format!("detected {} agent(s), configured {configured}, {hook_note} (all detected agents ready)", detected.len()), detected.into_iter().map(str::to_string).collect(), None)
}

fn count_telemetry_ops(path: &Path) -> Option<usize> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() <= 256 * 1024 {
        return Some(load_telemetry_events(path, false).len());
    }
    let raw = std::fs::read(path).ok()?;
    let ops = raw
        .split(|&b| b == b'\n')
        .filter(|line| {
            let s = line.trim_ascii();
            s.first() == Some(&b'{') && s.last() == Some(&b'}')
        })
        .count();
    Some(ops)
}

fn check_telemetry_ledger() -> DoctorCheck {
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
    if path.is_file() {
        let writable = std::fs::metadata(&path).is_ok_and(|m| !m.permissions().readonly());
        let readable_ops = if std::fs::File::open(&path).is_ok() { count_telemetry_ops(&path) } else { None };
        let Some(ops) = readable_ops.filter(|_| writable) else {
            return make_check(id, name, CheckStatus::Warn, format!("telemetry ledger file not readable/writable: {}", path.display()), Vec::new(), Some("Check permissions on telemetry ledger file"));
        };
        make_check(id, name, CheckStatus::Pass, format!("readable & writable ({}; {ops} recorded ops)", path.display()), Vec::new(), None)
    } else {
        make_check(id, name, CheckStatus::Pass, format!("dir readable & writable ({}; 0 recorded ops yet)", path.display()), Vec::new(), None)
    }
}

pub fn render_doctor_text(r: &DoctorReport) -> String {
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
    out.push_str(&format!(
        "\nSummary: {} PASS, {} WARN, {} FAIL (exit {})\n",
        r.pass_count, r.warn_count, r.fail_count, r.exit_code
    ));
    out
}

pub fn render_doctor_json(r: &DoctorReport) -> String {
    let overall = if r.fail_count > 0 { "FAIL" } else if r.warn_count > 0 { "WARN" } else { "PASS" };
    let mut out = String::from("{\n  \"version\": ");
    escape_json_str(&r.version, &mut out);
    out.push_str(",\n  \"workspaceRoot\": ");
    escape_json_str(&r.workspace_root.display().to_string(), &mut out);
    out.push_str(&format!(
        ",\n  \"status\": \"{overall}\",\n  \"exitCode\": {},\n  \"summary\": {{\"pass\": {}, \"warn\": {}, \"fail\": {}, \"total\": {}}},\n  \"checks\": [",
        r.exit_code, r.pass_count, r.warn_count, r.fail_count, r.checks.len()
    ));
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
