use std::str::FromStr;

use aice_telemetry::{
    ProblemFilter, ProblemKind, ProblemQueryExtra, ProblemSort, ProblemStatus, StatsFilter,
};

use crate::http::HttpRequest;

pub const DEFAULT_DETAIL_LIMIT: usize = 50;
pub const MAX_DETAIL_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailQuery {
    pub offset: usize,
    pub limit: usize,
    pub filter: ProblemFilter,
    pub extra: ProblemQueryExtra,
}

pub fn parse_detail_query(req: &HttpRequest) -> Result<DetailQuery, String> {
    let offset = match req.query_param("offset").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| format!("invalid offset: '{raw}'"))?,
        None => 0,
    };
    let limit = match req.query_param("limit").map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let parsed = raw
                .parse::<usize>()
                .map_err(|_| format!("invalid limit: '{raw}'"))?;
            if parsed == 0 {
                return Err("invalid limit: must be >= 1".to_string());
            }
            parsed.min(MAX_DETAIL_LIMIT)
        }
        None => DEFAULT_DETAIL_LIMIT,
    };
    let filter = parse_filter(req)?;
    let extra = parse_query_extra(req)?;
    Ok(DetailQuery {
        offset,
        limit,
        filter,
        extra,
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
    let window_ms = parse_window_ms(req)?;
    let hide_ephemeral = req
        .query_param("hide_ephemeral")
        .and_then(parse_flag)
        .unwrap_or(true);

    Ok(ProblemFilter {
        project: opt_param(req, "project"),
        status,
        kind,
        regressed: req.query_param("regressed").and_then(parse_flag),
        repeating: req.query_param("repeating").and_then(parse_flag),
        surface: opt_param(req, "surface"),
        operation: opt_param(req, "operation"),
        agent: opt_param(req, "agent"),
        window_ms,
        query: opt_param(req, "q"),
        hide_ephemeral,
        sort,
    })
}

pub fn parse_query_extra(req: &HttpRequest) -> Result<ProblemQueryExtra, String> {
    Ok(ProblemQueryExtra {
        version: opt_non_all(req, "version").map(str::to_string),
        since_ms: parse_opt_u64(req, "since_ms")?,
    })
}

pub fn parse_stats_filter(req: &HttpRequest) -> Result<StatsFilter, String> {
    let hide_ephemeral = req
        .query_param("hide_ephemeral")
        .and_then(parse_flag)
        .unwrap_or(true);
    Ok(StatsFilter {
        hide_ephemeral,
        version: opt_non_all(req, "version").map(str::to_string),
        window_ms: parse_window_ms(req)?,
        since_ms: parse_opt_u64(req, "since_ms")?,
    })
}

pub fn parse_flag(s: &str) -> Option<bool> {
    match s.trim() {
        "1" | "true" | "TRUE" | "yes" => Some(true),
        "0" | "false" | "FALSE" | "no" => Some(false),
        _ => None,
    }
}

fn parse_window_ms(req: &HttpRequest) -> Result<Option<u64>, String> {
    match opt_non_all(req, "window") {
        Some("24h") => Ok(Some(86_400_000)),
        Some("7d") => Ok(Some(604_800_000)),
        Some("30d") => Ok(Some(2_592_000_000)),
        Some(other) => Err(format!("invalid window: '{other}'")),
        None => Ok(None),
    }
}

fn parse_opt_u64(req: &HttpRequest, key: &str) -> Result<Option<u64>, String> {
    match req.query_param(key).map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => raw
            .parse::<u64>()
            .map(Some)
            .map_err(|_| format!("invalid {key}: '{raw}'")),
        None => Ok(None),
    }
}

fn opt_param(req: &HttpRequest, key: &str) -> Option<String> {
    req.query_param(key)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn opt_non_all<'a>(req: &'a HttpRequest, key: &str) -> Option<&'a str> {
    req.query_param(key)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
}
