use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};

use aice_governance::{JsonValue, escape_json_str, parse_json};
use aice_telemetry::{
    ManualProblemInput, ProblemStatePatch, ProblemStatus, SharedTelemetryCache,
    build_central_stats_json_filtered, central_project_detail_to_json, get_problem_detail_filtered,
    get_project_detail, list_projects, problem_detail_to_json, problem_summary_to_json,
    problems_list_to_json, projects_list_to_json, query_problems_filtered, render_problem_brief_md,
};

use crate::api_bulk::{
    format_bulk_solve_json, parse_bulk_solve_body, slim_global_gain_projects_json,
    validate_same_origin,
};
use crate::api_format::{
    DEFAULT_DETAIL_LIMIT, parse_detail_query, parse_filter, parse_flag, parse_query_extra,
    parse_stats_filter,
};
use crate::config::MonitorConfig;
use crate::http::{HttpRequest, HttpResponse};

pub struct MonitorContext {
    pub config: MonitorConfig,
    pub bind_display: String,
    pub cache: SharedTelemetryCache,
    cache_warmed: AtomicBool,
}

impl MonitorContext {
    pub fn new(config: MonitorConfig, bind_display: String) -> Self {
        Self {
            config,
            bind_display,
            cache: SharedTelemetryCache::new(),
            cache_warmed: AtomicBool::new(false),
        }
    }

    pub fn warm_cache(&self) {
        if self
            .cache
            .snapshot(
                Some(&self.config.telemetry_dir),
                self.config.transcripts_dir.as_deref(),
            )
            .is_ok()
        {
            self.cache_warmed.store(true, Ordering::Release);
        }
    }

    pub fn is_cache_warmed(&self) -> bool {
        self.cache_warmed.load(Ordering::Acquire)
    }

    fn snapshot(&self) -> Result<aice_telemetry::CentralTelemetrySnapshot, HttpResponse> {
        let snap = self
            .cache
            .snapshot_prefer_cached(
                Some(&self.config.telemetry_dir),
                self.config.transcripts_dir.as_deref(),
            )
            .map_err(|err| HttpResponse::error_json(500, &err))?;
        self.cache_warmed.store(true, Ordering::Release);
        Ok(snap)
    }
}

pub fn handle_health(ctx: &MonitorContext) -> HttpResponse {
    let mut out = String::from("{\"ok\":true,\"service\":\"aice-monitor\",\"version\":");
    escape_json_str(env!("CARGO_PKG_VERSION"), &mut out);
    out.push_str(",\"telemetryDir\":");
    escape_json_str(&ctx.config.telemetry_dir.to_string_lossy(), &mut out);
    out.push_str(",\"bind\":");
    escape_json_str(&ctx.bind_display, &mut out);
    out.push_str(",\"cacheWarmed\":");
    out.push_str(if ctx.is_cache_warmed() { "true" } else { "false" });
    out.push('}');
    HttpResponse::json(200, out)
}

pub fn handle_list_problems(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let filter = match parse_filter(req) {
        Ok(f) => f,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let extra = match parse_query_extra(req) {
        Ok(e) => e,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let resp = query_problems_filtered(&snap, &filter, &extra);
    HttpResponse::json(200, problems_list_to_json(&resp))
}

pub fn handle_get_problem(id: &str, req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let dq = match parse_detail_query(req) {
        Ok(q) => q,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match get_problem_detail_filtered(
        &snap,
        id,
        Some(&dq.filter),
        Some(&dq.extra),
        dq.offset,
        dq.limit,
    ) {
        Some(detail) => HttpResponse::json(200, problem_detail_to_json(&detail)),
        None => HttpResponse::error_json(404, "problem not found"),
    }
}

pub fn handle_get_problem_brief(id: &str, req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let filter = match parse_filter(req) {
        Ok(f) => f,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let extra = match parse_query_extra(req) {
        Ok(e) => e,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match get_problem_detail_filtered(&snap, id, Some(&filter), Some(&extra), 0, DEFAULT_DETAIL_LIMIT) {
        Some(detail) => HttpResponse::markdown(render_problem_brief_md(&detail)),
        None => HttpResponse::error_json(404, "problem not found"),
    }
}

pub fn handle_patch_problem(id: &str, req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let map = match parse_json_object(&req.body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let status = match map.get("status").and_then(JsonValue::as_str) {
        Some(raw) => match ProblemStatus::from_str(raw) {
            Ok(s) => Some(s),
            Err(_) => return HttpResponse::error_json(400, "'status' must be 'open' or 'solved'"),
        },
        None => None,
    };
    let patch = ProblemStatePatch {
        status,
        resolution_note: opt_str(&map, "resolutionNote"),
        fixed_in_version: opt_str(&map, "fixedInVersion"),
        fixed_commit: opt_str(&map, "fixedCommit"),
    };
    match ctx.cache.patch_problem_state(
        Some(&ctx.config.telemetry_dir),
        ctx.config.transcripts_dir.as_deref(),
        id,
        &patch,
    ) {
        Ok(summary) => {
            let body = format!("{{\"ok\":true,\"summary\":{}}}", problem_summary_to_json(&summary));
            HttpResponse::json(200, body)
        }
        Err(err) if err.starts_with("problem not found:") => {
            HttpResponse::error_json(404, "problem not found")
        }
        Err(err) => HttpResponse::error_json(500, &err),
    }
}

pub fn handle_create_problem(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let map = match parse_json_object(&req.body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let title = map.get("title").and_then(JsonValue::as_str).unwrap_or("").trim();
    if title.is_empty() {
        return HttpResponse::error_json(400, "'title' is required");
    }
    let input = ManualProblemInput {
        title: title.chars().take(240).collect(),
        project_root: map.get("projectRoot").and_then(JsonValue::as_str).unwrap_or("").trim().to_string(),
        category: opt_str(&map, "category"),
        description: opt_str(&map, "description").map(|s| s.chars().take(4000).collect()),
        file_path: opt_str(&map, "filePath"),
        operation: opt_str(&map, "operation"),
        surface: opt_str(&map, "surface"),
    };
    match ctx.cache.create_manual_problem(
        Some(&ctx.config.telemetry_dir),
        ctx.config.transcripts_dir.as_deref(),
        &input,
    ) {
        Ok(summary) => {
            let body = format!("{{\"ok\":true,\"summary\":{}}}", problem_summary_to_json(&summary));
            HttpResponse::json(201, body)
        }
        Err(err) => HttpResponse::error_json(500, &err),
    }
}

pub fn handle_bulk_solve(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    if let Err(msg) = validate_same_origin(req, &ctx.bind_display) {
        return HttpResponse::error_json(403, msg);
    }
    let map = match parse_json_object(&req.body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let body = match parse_bulk_solve_body(&map) {
        Ok(b) => b,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    match ctx.cache.bulk_solve_problems_before_version(
        Some(&ctx.config.telemetry_dir),
        ctx.config.transcripts_dir.as_deref(),
        &body.before_version,
        body.hide_ephemeral,
        body.before_ts_ms,
        body.note.as_deref(),
    ) {
        Ok(res) => HttpResponse::json(200, format_bulk_solve_json(&body.before_version, &res)),
        Err(err) => HttpResponse::error_json(500, &err),
    }
}

pub fn handle_projects(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let hide_ephemeral = req
        .query_param("hide_ephemeral")
        .and_then(parse_flag)
        .unwrap_or(true);
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let projects = list_projects(&snap, hide_ephemeral);
    HttpResponse::json(200, projects_list_to_json(&projects))
}

pub fn handle_project_detail(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let Some(root) = req.query_param("root").map(str::trim).filter(|s| !s.is_empty()) else {
        return HttpResponse::error_json(400, "missing 'root' query parameter");
    };
    if root.contains('\0') || root.split('/').any(|s| s == "..") {
        return HttpResponse::error_json(400, "invalid 'root' path");
    }
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match get_project_detail(&snap, root) {
        Some(detail) => HttpResponse::json(200, central_project_detail_to_json(&detail)),
        None => HttpResponse::error_json(404, "project not found"),
    }
}

pub fn handle_stats(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let filter = match parse_stats_filter(req) {
        Ok(f) => f,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let raw = build_central_stats_json_filtered(&snap, &filter);
    HttpResponse::json(200, slim_global_gain_projects_json(&raw))
}

fn parse_json_object(
    body: &[u8],
) -> Result<std::collections::BTreeMap<String, JsonValue>, HttpResponse> {
    let body_str = std::str::from_utf8(body)
        .map_err(|_| HttpResponse::error_json(400, "request body must be valid UTF-8"))?;
    let val = parse_json(body_str)
        .map_err(|e| HttpResponse::error_json(400, &format!("invalid JSON: {e}")))?;
    val.as_object()
        .cloned()
        .ok_or_else(|| HttpResponse::error_json(400, "JSON body must be an object"))
}

fn opt_str(map: &std::collections::BTreeMap<String, JsonValue>, key: &str) -> Option<String> {
    map.get(key).and_then(JsonValue::as_str).map(str::to_string)
}
