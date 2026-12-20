use std::sync::Mutex;

use aice_governance::{JsonValue, escape_json_str, parse_json};
use aice_telemetry::{GainQuery, build_gain_report};

use crate::api_format::{
    format_problem_brief_md, matches_filter, parse_filter, sort_problems, write_problem_json,
};
use crate::backend::{ManualInput, MonitorCache, PatchInput, ProblemRecord, now_epoch_ms};
use crate::config::MonitorConfig;
use crate::http::{HttpRequest, HttpResponse};

pub struct MonitorContext {
    pub config: MonitorConfig,
    pub bind_display: String,
    pub cache: Mutex<MonitorCache>,
}

impl MonitorContext {
    pub fn new(config: MonitorConfig, bind_display: String) -> Self {
        let cache = MonitorCache::new(config.telemetry_dir.clone(), config.transcripts_dir.clone());
        Self {
            config,
            bind_display,
            cache: Mutex::new(cache),
        }
    }
}

pub fn handle_health(ctx: &MonitorContext) -> HttpResponse {
    let mut out = String::from("{\"ok\":true,\"service\":\"aice-monitor\",\"version\":");
    escape_json_str(env!("CARGO_PKG_VERSION"), &mut out);
    out.push_str(",\"telemetryDir\":");
    escape_json_str(&ctx.config.telemetry_dir.to_string_lossy(), &mut out);
    out.push_str(",\"bind\":");
    escape_json_str(&ctx.bind_display, &mut out);
    out.push('}');
    HttpResponse::json(200, out)
}

pub fn handle_list_problems(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let filter = parse_filter(req);
    let mut guard = match ctx.cache.lock() {
        Ok(g) => g,
        Err(_) => return HttpResponse::error_json(500, "cache lock poisoned"),
    };
    guard.refresh_if_stale();
    let now_ms = now_epoch_ms();
    let mut items: Vec<&ProblemRecord> = guard
        .snapshot
        .problems
        .iter()
        .filter(|p| matches_filter(p, &filter, now_ms))
        .collect();
    sort_problems(&mut items, &filter.sort);

    let (open, solved, regressed, repeating, silent) = count_problems(&guard.snapshot.problems);
    let mut out = format!(
        "{{\"ok\":true,\"counts\":{{\"open\":{open},\"solved\":{solved},\"regressed\":{regressed},\"repeating\":{repeating},\"silentPatterns\":{silent}}},\"total\":{},\"problems\":[",
        items.len()
    );
    for (i, p) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_problem_json(p, &mut out);
    }
    out.push_str("]}");
    HttpResponse::json(200, out)
}

pub fn handle_get_problem(id: &str, ctx: &MonitorContext) -> HttpResponse {
    let mut guard = match ctx.cache.lock() {
        Ok(g) => g,
        Err(_) => return HttpResponse::error_json(500, "cache lock poisoned"),
    };
    guard.refresh_if_stale();
    let Some(p) = guard.snapshot.problems.iter().find(|p| p.id == id) else {
        return HttpResponse::error_json(404, "problem not found");
    };
    let mut out = String::from("{\"ok\":true,\"problem\":");
    write_problem_json(p, &mut out);
    out.push('}');
    HttpResponse::json(200, out)
}

pub fn handle_get_problem_brief(id: &str, ctx: &MonitorContext) -> HttpResponse {
    let mut guard = match ctx.cache.lock() {
        Ok(g) => g,
        Err(_) => return HttpResponse::error_json(500, "cache lock poisoned"),
    };
    guard.refresh_if_stale();
    let Some(p) = guard.snapshot.problems.iter().find(|p| p.id == id) else {
        return HttpResponse::error_json(404, "problem not found");
    };
    HttpResponse::markdown(format_problem_brief_md(p))
}

pub fn handle_patch_problem(id: &str, req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let body_str = match std::str::from_utf8(&req.body) {
        Ok(s) => s,
        Err(_) => return HttpResponse::error_json(400, "request body must be valid UTF-8"),
    };
    let val = match parse_json(body_str) {
        Ok(v) => v,
        Err(e) => return HttpResponse::error_json(400, &format!("invalid JSON: {e}")),
    };
    let Some(map) = val.as_object() else {
        return HttpResponse::error_json(400, "JSON body must be an object");
    };
    let Some(status) = map.get("status").and_then(JsonValue::as_str) else {
        return HttpResponse::error_json(400, "missing 'status' field");
    };
    if status != "open" && status != "solved" {
        return HttpResponse::error_json(400, "'status' must be 'open' or 'solved'");
    }
    let patch = PatchInput {
        status: status.to_string(),
        resolution_note: map.get("resolutionNote").and_then(JsonValue::as_str).map(str::to_string),
        fixed_in_version: map.get("fixedInVersion").and_then(JsonValue::as_str).map(str::to_string),
        fixed_commit: map.get("fixedCommit").and_then(JsonValue::as_str).map(str::to_string),
    };
    let mut guard = match ctx.cache.lock() {
        Ok(g) => g,
        Err(_) => return HttpResponse::error_json(500, "cache lock poisoned"),
    };
    match guard.patch_state(id, patch) {
        Ok(Some(p)) => {
            let mut out = String::from("{\"ok\":true,\"problem\":");
            write_problem_json(&p, &mut out);
            out.push('}');
            HttpResponse::json(200, out)
        }
        Ok(None) => HttpResponse::error_json(404, "problem not found"),
        Err(e) => HttpResponse::error_json(500, &e),
    }
}

pub fn handle_create_problem(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let body_str = match std::str::from_utf8(&req.body) {
        Ok(s) => s,
        Err(_) => return HttpResponse::error_json(400, "request body must be valid UTF-8"),
    };
    let val = match parse_json(body_str) {
        Ok(v) => v,
        Err(e) => return HttpResponse::error_json(400, &format!("invalid JSON: {e}")),
    };
    let Some(map) = val.as_object() else {
        return HttpResponse::error_json(400, "JSON body must be an object");
    };
    let title = map.get("title").and_then(JsonValue::as_str).unwrap_or("").trim();
    if title.is_empty() {
        return HttpResponse::error_json(400, "'title' is required");
    }
    let input = ManualInput {
        title: title.chars().take(240).collect(),
        project_root: map.get("projectRoot").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        category: map.get("category").and_then(JsonValue::as_str).unwrap_or("manual").to_string(),
        description: map.get("description").and_then(JsonValue::as_str).unwrap_or("").chars().take(4000).collect(),
        file_path: map.get("filePath").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        operation: map.get("operation").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        surface: map.get("surface").and_then(JsonValue::as_str).unwrap_or("web").to_string(),
    };
    let mut guard = match ctx.cache.lock() {
        Ok(g) => g,
        Err(_) => return HttpResponse::error_json(500, "cache lock poisoned"),
    };
    match guard.create_manual(input) {
        Ok(p) => {
            let mut out = String::from("{\"ok\":true,\"problem\":");
            write_problem_json(&p, &mut out);
            out.push('}');
            HttpResponse::json(201, out)
        }
        Err(e) => HttpResponse::error_json(500, &e),
    }
}

pub fn handle_projects(ctx: &MonitorContext) -> HttpResponse {
    let mut guard = match ctx.cache.lock() {
        Ok(g) => g,
        Err(_) => return HttpResponse::error_json(500, "cache lock poisoned"),
    };
    guard.refresh_if_stale();
    HttpResponse::json(200, guard.projects_summary_json())
}

pub fn handle_project_detail(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let Some(root) = req.query_param("root").map(str::trim).filter(|s| !s.is_empty()) else {
        return HttpResponse::error_json(400, "missing 'root' query parameter");
    };
    if root.contains('\0') || root.split('/').any(|s| s == "..") {
        return HttpResponse::error_json(400, "invalid 'root' path");
    }
    let report = build_gain_report(&GainQuery {
        telemetry_path: Some(ctx.config.telemetry_dir.join("gains.jsonl")),
        project: Some(root.to_string()),
        ..GainQuery::default()
    });
    let mut out = String::from("{\"ok\":true,\"projectRoot\":");
    escape_json_str(root, &mut out);
    out.push_str(&format!(
        ",\"operations\":{},\"nativeTokens\":{},\"aiceTokens\":{},\"savedTokens\":{}}}",
        report.total_operations, report.native_cl100k, report.aice_cl100k, report.saved_cl100k
    ));
    HttpResponse::json(200, out)
}

pub fn handle_stats(ctx: &MonitorContext) -> HttpResponse {
    let mut guard = match ctx.cache.lock() {
        Ok(g) => g,
        Err(_) => return HttpResponse::error_json(500, "cache lock poisoned"),
    };
    guard.refresh_if_stale();
    let (open, solved, regressed, repeating, silent) = count_problems(&guard.snapshot.problems);
    let json = format!(
        "{{\"ok\":true,\"problems\":{{\"open\":{open},\"solved\":{solved},\"regressed\":{regressed},\"repeating\":{repeating},\"silentPatterns\":{silent}}},\"ledger\":{{\"errors\":{},\"gains\":{},\"routing\":{}}}}}",
        guard.snapshot.total_errors, guard.snapshot.total_gains, guard.snapshot.total_routing
    );
    HttpResponse::json(200, json)
}

fn count_problems(problems: &[ProblemRecord]) -> (usize, usize, usize, usize, usize) {
    let open = problems.iter().filter(|p| p.status == "open").count();
    let solved = problems.iter().filter(|p| p.status == "solved").count();
    let regressed = problems.iter().filter(|p| p.regressed).count();
    let repeating = problems.iter().filter(|p| p.occurrences >= 2).count();
    let silent = problems.iter().filter(|p| p.kind == "silent_pattern").count();
    (open, solved, regressed, repeating, silent)
}
