use std::str::FromStr;

use aice_telemetry::{
    CompleteLogFilter, DEFAULT_COMPLETE_LOG_LIMIT, LogExportFormat, LogSort, LogStream,
    MAX_COMPLETE_LOG_LIMIT, complete_logs_to_json, export_complete_logs, query_complete_logs,
};

use crate::api::MonitorContext;
use crate::api_format::{opt_non_all, opt_param, parse_flag, parse_opt_u64, parse_window_ms};
use crate::http::{HttpRequest, HttpResponse};

const VALID_LOG_STATUSES: &[&str] = &[
    "error", "benign", "ok", "win", "neutral", "loss", "truncated", "blocked", "fallback",
    "bypass", "open", "solved",
];

pub fn parse_complete_log_filter(req: &HttpRequest) -> Result<CompleteLogFilter, String> {
    let stream = match req.query_param("stream").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => LogStream::from_str(raw).map_err(|_| format!("invalid stream: '{raw}'"))?,
        None => LogStream::All,
    };
    let sort = match req.query_param("sort").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => LogSort::from_str(raw).map_err(|_| format!("invalid sort: '{raw}'"))?,
        None => LogSort::Newest,
    };
    let offset = match req.query_param("offset").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => raw.parse::<usize>().map_err(|_| format!("invalid offset: '{raw}'"))?,
        None => 0,
    };
    let limit = match req.query_param("limit").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let parsed = raw.parse::<usize>().map_err(|_| format!("invalid limit: '{raw}'"))?;
            if parsed == 0 {
                return Err("invalid limit: must be >= 1".to_string());
            }
            parsed.min(MAX_COMPLETE_LOG_LIMIT)
        }
        None => DEFAULT_COMPLETE_LOG_LIMIT,
    };
    let hide_ephemeral = match req.query_param("hide_ephemeral").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => parse_flag(raw).ok_or_else(|| format!("invalid hide_ephemeral: '{raw}'"))?,
        None => true,
    };
    let status = match opt_non_all(req, "status") {
        Some(raw) => {
            let low = raw.to_ascii_lowercase();
            if !VALID_LOG_STATUSES.contains(&low.as_str()) {
                return Err(format!("invalid status: '{raw}'"));
            }
            Some(low)
        }
        None => None,
    };
    let operation = opt_non_all(req, "operation")
        .or_else(|| opt_non_all(req, "op"))
        .map(str::to_string);

    Ok(CompleteLogFilter {
        stream,
        project: opt_param(req, "project"),
        version: opt_non_all(req, "version").map(str::to_string),
        window_ms: parse_window_ms(req)?,
        since_ms: parse_opt_u64(req, "since_ms")?,
        surface: opt_non_all(req, "surface").map(str::to_string),
        operation,
        category: opt_non_all(req, "category").map(str::to_string),
        fingerprint: opt_param(req, "fingerprint"),
        problem_id: opt_param(req, "problem_id"),
        status,
        query: opt_param(req, "q"),
        hide_ephemeral,
        sort,
        offset,
        limit,
    })
}

pub fn handle_get_logs(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let filter = match parse_complete_log_filter(req) {
        Ok(f) => f,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let resp = query_complete_logs(&snap, &filter);
    HttpResponse::json(200, complete_logs_to_json(&resp))
}

pub fn handle_export_logs(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    let filter = match parse_complete_log_filter(req) {
        Ok(f) => f,
        Err(msg) => return HttpResponse::error_json(400, &msg),
    };
    let format = match req.query_param("format").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => match LogExportFormat::from_str(raw) {
            Ok(f) => f,
            Err(()) => return HttpResponse::error_json(400, &format!("invalid format: '{raw}'")),
        },
        None => LogExportFormat::Ndjson,
    };
    let snap = match ctx.snapshot() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let (body, count) = export_complete_logs(&snap, &filter, format);
    let disp = format!("attachment; filename=\"aice-logs.{}\"", format.as_str());
    HttpResponse::new(200, format.content_type(), body.into_bytes())
        .with_header("Content-Disposition", disp)
        .with_header("X-Aice-Total-Rows", count.to_string())
}
