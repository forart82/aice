use std::sync::atomic::{AtomicBool, Ordering};

use aice_governance::escape_json_str;
use aice_telemetry::{
    SharedTelemetryCache, build_central_stats_json_filtered_ext, central_project_detail_to_json,
    get_problem_detail_with_options, get_problem_detail_with_search, get_project_detail_filtered,
    list_projects_filtered, problem_detail_to_json, problem_summary_to_json, problems_list_to_json,
    projects_list_to_json, query_problems_with_options, render_problem_brief_md,
    run_background_transcript_backfill,
};

use crate::api_bulk::{
    format_bulk_solve_json, parse_bulk_solve_body, slim_global_gain_projects_json,
    validate_same_origin,
};
use crate::api_format::{
    DEFAULT_DETAIL_LIMIT, parse_detail_query, parse_filter, parse_json_object,
    parse_manual_problem_body, parse_patch_body, parse_project_scope_query, parse_query_options,
    parse_stats_filter,
};
use crate::api_preview::{inject_bulk_solve_preview_json, preview_for_list_query};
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

    pub fn run_transcript_backfill(&self, shutdown: &AtomicBool) {
        let _ = run_background_transcript_backfill(
            &self.cache,
            Some(&self.config.telemetry_dir),
            self.config.transcripts_dir.as_deref(),
            shutdown,
        );
    }

    pub(crate) fn snapshot(&self) -> Result<aice_telemetry::CentralTelemetrySnapshot, HttpResponse> {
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
    let opts = match parse_query_options(req) {
        Ok(o) => o,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let resp = query_problems_with_options(&snap, &filter, &opts);
    let target_ver = env!("CARGO_PKG_VERSION");
    let preview = preview_for_list_query(&snap, target_ver, &filter, &opts);
    let raw = problems_list_to_json(&resp);
    HttpResponse::json(200, inject_bulk_solve_preview_json(&raw, &preview))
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
    match get_problem_detail_with_search(
        &snap,
        id,
        Some(&dq.filter),
        Some(&dq.opts),
        &dq.search,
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
    let opts = match parse_query_options(req) {
        Ok(o) => o,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match get_problem_detail_with_options(
        &snap,
        id,
        Some(&filter),
        Some(&opts),
        0,
        DEFAULT_DETAIL_LIMIT,
    ) {
        Some(detail) => HttpResponse::markdown(render_problem_brief_md(&detail)),
        None => HttpResponse::error_json(404, "problem not found"),
    }
}

pub fn handle_patch_problem(id: &str, req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    if let Err(msg) = validate_same_origin(req, &ctx.bind_display) {
        return HttpResponse::error_json(403, msg);
    }
    let map = match parse_json_object(&req.body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let patch = match parse_patch_body(&map) {
        Ok(p) => p,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    match ctx.cache.patch_problem_state(
        Some(&ctx.config.telemetry_dir),
        ctx.config.transcripts_dir.as_deref(),
        id,
        &patch,
    ) {
        Ok(summary) => HttpResponse::json(
            200,
            format!("{{\"ok\":true,\"summary\":{}}}", problem_summary_to_json(&summary)),
        ),
        Err(err) if err.starts_with("problem not found:") => {
            HttpResponse::error_json(404, "problem not found")
        }
        Err(err) => HttpResponse::error_json(500, &err),
    }
}

pub fn handle_create_problem(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    if let Err(msg) = validate_same_origin(req, &ctx.bind_display) {
        return HttpResponse::error_json(403, msg);
    }
    let map = match parse_json_object(&req.body) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let input = match parse_manual_problem_body(&map) {
        Ok(i) => i,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    match ctx.cache.create_manual_problem(
        Some(&ctx.config.telemetry_dir),
        ctx.config.transcripts_dir.as_deref(),
        &input,
    ) {
        Ok(summary) => HttpResponse::json(
            201,
            format!("{{\"ok\":true,\"summary\":{}}}", problem_summary_to_json(&summary)),
        ),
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
    match ctx.cache.bulk_solve_problems_before_version_scoped(
        Some(&ctx.config.telemetry_dir),
        ctx.config.transcripts_dir.as_deref(),
        &body.before_version,
        &body.scope,
        body.before_ts_ms,
        body.note.as_deref(),
    ) {
        Ok(res) => HttpResponse::json(200, format_bulk_solve_json(&body.before_version, &res)),
        Err(err) => HttpResponse::error_json(500, &err),
    }
}

pub fn handle_projects(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let scope = match parse_project_scope_query(req) {
        Ok(s) => s,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let projects = list_projects_filtered(
        &snap,
        scope.hide_ephemeral,
        scope.version.as_deref(),
        scope.window_ms,
        scope.since_ms,
    );
    HttpResponse::json(200, projects_list_to_json(&projects))
}

pub fn handle_project_detail(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let Some(root) = req.query_param("root").map(str::trim).filter(|s| !s.is_empty()) else {
        return HttpResponse::error_json(400, "missing 'root' query parameter");
    };
    if root.contains('\0') || root.split('/').any(|s| s == "..") {
        return HttpResponse::error_json(400, "invalid 'root' path");
    }
    let scope = match parse_project_scope_query(req) {
        Ok(s) => s,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match get_project_detail_filtered(
        &snap,
        root,
        scope.hide_ephemeral,
        scope.version.as_deref(),
        scope.window_ms,
        scope.since_ms,
    ) {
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
    let raw = build_central_stats_json_filtered_ext(&snap, &filter);
    HttpResponse::json(200, slim_global_gain_projects_json(&raw))
}
