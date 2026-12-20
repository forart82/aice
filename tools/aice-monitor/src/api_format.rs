use aice_governance::escape_json_str;
use aice_telemetry::env::is_ephemeral_path;

use crate::backend::{ProblemFilter, ProblemRecord};
use crate::http::HttpRequest;

pub fn parse_filter(req: &HttpRequest) -> ProblemFilter {
    ProblemFilter {
        project: opt_param(req, "project"),
        status: opt_non_all(req, "status"),
        kind: opt_non_all(req, "kind"),
        regressed: req.query_param("regressed").and_then(parse_flag),
        repeating: req.query_param("repeating").and_then(parse_flag),
        surface: opt_param(req, "surface"),
        operation: opt_param(req, "operation"),
        agent: opt_param(req, "agent"),
        window: opt_non_all(req, "window"),
        q: req
            .query_param("q")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase()),
        hide_ephemeral: req
            .query_param("hide_ephemeral")
            .and_then(parse_flag)
            .unwrap_or(false),
        sort: req.query_param("sort").unwrap_or("open_first").to_string(),
    }
}

pub fn matches_filter(p: &ProblemRecord, f: &ProblemFilter, now_ms: u64) -> bool {
    if let Some(st) = &f.status
        && &p.status != st
    {
        return false;
    }
    if let Some(k) = &f.kind
        && &p.kind != k
    {
        return false;
    }
    if let Some(r) = f.regressed
        && p.regressed != r
    {
        return false;
    }
    if let Some(rep) = f.repeating
        && (p.occurrences >= 2) != rep
    {
        return false;
    }
    if let Some(proj) = &f.project
        && !p.projects.iter().any(|x| x.contains(proj.as_str()))
    {
        return false;
    }
    if let Some(s) = &f.surface
        && !p.surfaces.iter().any(|x| x == s)
    {
        return false;
    }
    if let Some(op) = &f.operation
        && !p.operations.iter().any(|x| x == op)
    {
        return false;
    }
    if let Some(ag) = &f.agent
        && !p.agents.iter().any(|x| x == ag)
    {
        return false;
    }
    if f.hide_ephemeral
        && !p.projects.is_empty()
        && p.projects
            .iter()
            .all(|r| is_ephemeral_path(std::path::Path::new(r)))
    {
        return false;
    }
    if let Some(win) = &f.window {
        let span_ms = match win.as_str() {
            "24h" => 86_400_000,
            "7d" => 604_800_000,
            "30d" => 2_592_000_000,
            _ => 0,
        };
        if span_ms > 0 && p.last_seen_ms > 0 && now_ms.saturating_sub(p.last_seen_ms) > span_ms {
            return false;
        }
    }
    if let Some(q) = &f.q {
        let hay = format!("{} {} {} {}", p.title, p.category, p.description, p.sample_message)
            .to_ascii_lowercase();
        if !hay.contains(q.as_str()) {
            return false;
        }
    }
    true
}

pub fn sort_problems(items: &mut [&ProblemRecord], sort: &str) {
    match sort {
        "recurrence" => items.sort_by(|a, b| {
            b.occurrences
                .cmp(&a.occurrences)
                .then(b.last_seen_ms.cmp(&a.last_seen_ms))
        }),
        "wasted" => items.sort_by(|a, b| {
            b.wasted_tokens
                .cmp(&a.wasted_tokens)
                .then(b.occurrences.cmp(&a.occurrences))
        }),
        "recent" => items.sort_by_key(|b| std::cmp::Reverse(b.last_seen_ms)),
        _ => items.sort_by(|a, b| {
            (a.status != "open")
                .cmp(&(b.status != "open"))
                .then(b.regressed.cmp(&a.regressed))
                .then(b.occurrences.cmp(&a.occurrences))
                .then(b.wasted_tokens.cmp(&a.wasted_tokens))
                .then(b.last_seen_ms.cmp(&a.last_seen_ms))
        }),
    }
}

pub fn write_problem_json(p: &ProblemRecord, out: &mut String) {
    out.push_str("{\"id\":");
    escape_json_str(&p.id, out);
    out.push_str(",\"kind\":");
    escape_json_str(&p.kind, out);
    out.push_str(",\"status\":");
    escape_json_str(&p.status, out);
    out.push_str(&format!(
        ",\"regressed\":{},\"regressionCount\":{},\"title\":",
        p.regressed, p.regression_count
    ));
    escape_json_str(&p.title, out);
    out.push_str(",\"category\":");
    escape_json_str(&p.category, out);
    out.push_str(",\"description\":");
    escape_json_str(&p.description, out);
    out.push_str(&format!(
        ",\"occurrences\":{},\"wastedTokens\":{},\"firstSeenMs\":{},\"lastSeenMs\":{},\"projects\":",
        p.occurrences, p.wasted_tokens, p.first_seen_ms, p.last_seen_ms
    ));
    write_str_array(&p.projects, out);
    out.push_str(",\"affectedFiles\":");
    write_str_array(&p.files, out);
    out.push_str(",\"surfaces\":");
    write_str_array(&p.surfaces, out);
    out.push_str(",\"operations\":");
    write_str_array(&p.operations, out);
    out.push_str(",\"agents\":");
    write_str_array(&p.agents, out);
    out.push_str(",\"sampleMessage\":");
    escape_json_str(&p.sample_message, out);
    out.push_str(",\"resolutionNote\":");
    escape_json_str(&p.resolution_note, out);
    out.push_str(",\"fixedInVersion\":");
    escape_json_str(&p.fixed_in_version, out);
    out.push_str(",\"fixedCommit\":");
    escape_json_str(&p.fixed_commit, out);
    out.push('}');
}

pub fn format_problem_brief_md(p: &ProblemRecord) -> String {
    let sample = if p.sample_message.is_empty() {
        &p.description
    } else {
        &p.sample_message
    };
    let fence = if sample.contains("```") { "````" } else { "```" };
    format!(
        "# {}\n\n- **ID:** `{}`\n- **Kind:** `{}`\n- **Status:** `{}` (regressed: {})\n- **Category:** `{}`\n- **Occurrences:** {}\n- **Wasted Tokens:** {}\n- **Projects:** {}\n- **Files:** {}\n\n## Sample\n\n{fence}\n{}\n{fence}\n",
        p.title,
        p.id,
        p.kind,
        p.status,
        p.regressed,
        p.category,
        p.occurrences,
        p.wasted_tokens,
        p.projects.join(", "),
        p.files.join(", "),
        sample,
    )
}

fn write_str_array(vals: &[String], out: &mut String) {
    out.push('[');
    for (i, v) in vals.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        escape_json_str(v, out);
    }
    out.push(']');
}

fn opt_param(req: &HttpRequest, key: &str) -> Option<String> {
    req.query_param(key)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn opt_non_all(req: &HttpRequest, key: &str) -> Option<String> {
    req.query_param(key)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_string)
}

fn parse_flag(s: &str) -> Option<bool> {
    match s {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}
