use std::collections::BTreeMap;
use std::str::FromStr;

use aice_governance::{JsonValue, parse_json};
use aice_telemetry::{
    LogSort, ManualProblemInput, ProblemDetailSearchOptions, ProblemFilter, ProblemKind,
    ProblemQueryOptions, ProblemSort, ProblemStatePatch, ProblemStatus, StatsFilterExt,
};

use crate::http::{HttpRequest, HttpResponse};

pub const DEFAULT_DETAIL_LIMIT: usize = 50;
pub const MAX_DETAIL_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailQuery {
    pub offset: usize,
    pub limit: usize,
    pub filter: ProblemFilter,
    pub opts: ProblemQueryOptions,
    pub search: ProblemDetailSearchOptions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectScopeQuery {
    pub hide_ephemeral: bool,
    pub version: Option<String>,
    pub window_ms: Option<u64>,
    pub since_ms: Option<u64>,
}

pub fn parse_json_object(body: &[u8]) -> Result<BTreeMap<String, JsonValue>, HttpResponse> {
    let body_str = std::str::from_utf8(body)
        .map_err(|_| HttpResponse::error_json(400, "request body must be valid UTF-8"))?;
    let val = parse_json(body_str)
        .map_err(|e| HttpResponse::error_json(400, &format!("invalid JSON: {e}")))?;
    val.as_object()
        .cloned()
        .ok_or_else(|| HttpResponse::error_json(400, "JSON body must be an object"))
}

pub fn parse_patch_body(map: &BTreeMap<String, JsonValue>) -> Result<ProblemStatePatch, String> {
    let status = match map.get("status").and_then(JsonValue::as_str) {
        Some(raw) => Some(
            ProblemStatus::from_str(raw)
                .map_err(|_| "'status' must be 'open' or 'solved'".to_string())?,
        ),
        None => None,
    };
    Ok(ProblemStatePatch {
        status,
        resolution_note: opt_str(map, "resolutionNote"),
        fixed_in_version: opt_str(map, "fixedInVersion"),
        fixed_commit: opt_str(map, "fixedCommit"),
    })
}

pub fn parse_manual_problem_body(
    map: &BTreeMap<String, JsonValue>,
) -> Result<ManualProblemInput, String> {
    let title = map.get("title").and_then(JsonValue::as_str).unwrap_or("").trim();
    if title.is_empty() {
        return Err("'title' is required".to_string());
    }
    Ok(ManualProblemInput {
        title: title.chars().take(240).collect(),
        project_root: map
            .get("projectRoot")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        category: opt_str(map, "category"),
        description: opt_str(map, "description").map(|s| s.chars().take(16_384).collect()),
        file_path: opt_str(map, "filePath"),
        operation: opt_str(map, "operation"),
        surface: opt_str(map, "surface"),
    })
}

pub fn parse_detail_query(req: &HttpRequest) -> Result<DetailQuery, String> {
    let raw_off = req.query_param("occ_offset").or_else(|| req.query_param("offset"));
    let offset = match raw_off.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => raw.parse::<usize>().map_err(|_| format!("invalid offset: '{raw}'"))?,
        None => 0,
    };
    let raw_lim = req.query_param("occ_limit").or_else(|| req.query_param("limit"));
    let limit = match raw_lim.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let parsed = raw.parse::<usize>().map_err(|_| format!("invalid limit: '{raw}'"))?;
            if parsed == 0 {
                return Err("invalid limit: must be >= 1".to_string());
            }
            parsed.min(MAX_DETAIL_LIMIT)
        }
        None => DEFAULT_DETAIL_LIMIT,
    };
    let sort_oldest = match req.query_param("occ_sort").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => LogSort::from_str(raw).map_err(|_| format!("invalid occ_sort: '{raw}'"))? == LogSort::Oldest,
        None => false,
    };
    let search = ProblemDetailSearchOptions { query: opt_param(req, "occ_q"), sort_oldest };
    Ok(DetailQuery {
        offset,
        limit,
        filter: parse_filter(req)?,
        opts: parse_query_options(req)?,
        search,
    })
}

pub fn parse_filter(req: &HttpRequest) -> Result<ProblemFilter, String> {
    let status = match opt_non_all(req, "status") {
        Some(raw) => Some(ProblemStatus::from_str(raw).map_err(|_| format!("invalid status: '{raw}'"))?),
        None => None,
    };
    let kind = match opt_non_all(req, "kind") {
        Some(raw) => Some(ProblemKind::from_str(raw).map_err(|_| format!("invalid kind: '{raw}'"))?),
        None => None,
    };
    let sort = match req.query_param("sort").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => ProblemSort::from_str(raw).map_err(|_| format!("invalid sort: '{raw}'"))?,
        None => ProblemSort::OpenFirst,
    };
    Ok(ProblemFilter {
        project: opt_param(req, "project"),
        status,
        kind,
        regressed: req.query_param("regressed").and_then(parse_flag),
        repeating: req.query_param("repeating").and_then(parse_flag),
        surface: opt_param(req, "surface"),
        operation: opt_param(req, "operation"),
        agent: opt_param(req, "agent"),
        window_ms: parse_window_ms(req)?,
        query: opt_param(req, "q"),
        hide_ephemeral: req.query_param("hide_ephemeral").and_then(parse_flag).unwrap_or(true),
        sort,
    })
}

pub fn parse_query_options(req: &HttpRequest) -> Result<ProblemQueryOptions, String> {
    Ok(ProblemQueryOptions {
        version: opt_non_all(req, "version").map(str::to_string),
        since_ms: parse_opt_u64(req, "since_ms")?,
        category: opt_non_all(req, "category").map(str::to_string),
    })
}

pub fn parse_project_scope_query(req: &HttpRequest) -> Result<ProjectScopeQuery, String> {
    Ok(ProjectScopeQuery {
        hide_ephemeral: req.query_param("hide_ephemeral").and_then(parse_flag).unwrap_or(true),
        version: opt_non_all(req, "version").map(str::to_string),
        window_ms: parse_window_ms(req)?,
        since_ms: parse_opt_u64(req, "since_ms")?,
    })
}

pub fn parse_stats_filter(req: &HttpRequest) -> Result<StatsFilterExt, String> {
    let scope = parse_project_scope_query(req)?;
    Ok(StatsFilterExt {
        hide_ephemeral: scope.hide_ephemeral,
        project: opt_param(req, "project"),
        version: scope.version,
        window_ms: scope.window_ms,
        since_ms: scope.since_ms,
    })
}

pub fn parse_flag(s: &str) -> Option<bool> {
    match s.trim() {
        "1" | "true" | "TRUE" | "yes" => Some(true),
        "0" | "false" | "FALSE" | "no" => Some(false),
        _ => None,
    }
}

pub fn parse_window_str(raw: &str) -> Result<Option<u64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    match trimmed {
        "24h" => Ok(Some(86_400_000)),
        "7d" => Ok(Some(604_800_000)),
        "30d" => Ok(Some(2_592_000_000)),
        other => Err(format!("invalid window: '{other}'")),
    }
}

pub(crate) fn parse_window_ms(req: &HttpRequest) -> Result<Option<u64>, String> {
    match opt_non_all(req, "window") {
        Some(raw) => parse_window_str(raw),
        None => Ok(None),
    }
}

pub(crate) fn parse_opt_u64(req: &HttpRequest, key: &str) -> Result<Option<u64>, String> {
    match req.query_param(key).map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => raw.parse::<u64>().map(Some).map_err(|_| format!("invalid {key}: '{raw}'")),
        None => Ok(None),
    }
}

pub(crate) fn opt_param(req: &HttpRequest, key: &str) -> Option<String> {
    req.query_param(key).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

pub(crate) fn opt_non_all<'a>(req: &'a HttpRequest, key: &str) -> Option<&'a str> {
    req.query_param(key)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
}

fn opt_str(map: &BTreeMap<String, JsonValue>, key: &str) -> Option<String> {
    map.get(key).and_then(JsonValue::as_str).map(str::to_string)
}
