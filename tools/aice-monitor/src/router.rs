use crate::api::{
    MonitorContext, handle_bulk_solve, handle_create_problem, handle_get_problem,
    handle_get_problem_brief, handle_health, handle_list_problems, handle_patch_problem,
    handle_project_detail, handle_projects, handle_stats,
};
use crate::api_logs::{handle_export_logs, handle_get_logs};
use crate::http::{HttpRequest, HttpResponse};
use crate::static_assets::serve_static;
use crate::url::{decode_path_segment, has_traversal_in_path};

pub fn route_request(req: &HttpRequest, ctx: &MonitorContext) -> HttpResponse {
    if has_traversal_in_path(&req.raw_path) {
        return HttpResponse::error_json(400, "path traversal not permitted");
    }
    let method = req.method.as_str();
    let is_get_or_head = method == "GET" || method == "HEAD";
    let path = req.raw_path.as_str();

    if let Some(resp) = serve_static(path) {
        return if is_get_or_head {
            resp
        } else {
            HttpResponse::method_not_allowed("GET, HEAD")
        };
    }

    match path {
        "/api/health" => {
            if is_get_or_head {
                handle_health(ctx)
            } else {
                HttpResponse::method_not_allowed("GET, HEAD")
            }
        }
        "/api/problems" => match method {
            "GET" | "HEAD" => handle_list_problems(req, ctx),
            "POST" => handle_create_problem(req, ctx),
            _ => HttpResponse::method_not_allowed("GET, HEAD, POST"),
        },
        "/api/problems/bulk-solve" => {
            if method == "POST" {
                handle_bulk_solve(req, ctx)
            } else {
                HttpResponse::method_not_allowed("POST")
            }
        }
        "/api/projects" => {
            if is_get_or_head {
                handle_projects(req, ctx)
            } else {
                HttpResponse::method_not_allowed("GET, HEAD")
            }
        }
        "/api/projects/detail" => {
            if is_get_or_head {
                handle_project_detail(req, ctx)
            } else {
                HttpResponse::method_not_allowed("GET, HEAD")
            }
        }
        "/api/stats" => {
            if is_get_or_head {
                handle_stats(req, ctx)
            } else {
                HttpResponse::method_not_allowed("GET, HEAD")
            }
        }
        "/api/logs" => {
            if is_get_or_head {
                handle_get_logs(req, ctx)
            } else {
                HttpResponse::method_not_allowed("GET, HEAD")
            }
        }
        "/api/logs/export" => {
            if is_get_or_head {
                handle_export_logs(req, ctx)
            } else {
                HttpResponse::method_not_allowed("GET, HEAD")
            }
        }
        _ if path.starts_with("/api/problems/") => route_problem_item(req, ctx, &path["/api/problems/".len()..]),
        _ => HttpResponse::error_json(404, "not found"),
    }
}

fn route_problem_item(req: &HttpRequest, ctx: &MonitorContext, tail: &str) -> HttpResponse {
    let method = req.method.as_str();
    let is_get_or_head = method == "GET" || method == "HEAD";
    if let Some(raw_id) = tail.strip_suffix("/brief.md") {
        let id = match decode_path_segment(raw_id) {
            Ok(v) => v,
            Err(e) => return HttpResponse::error_json(400, &e),
        };
        if is_get_or_head {
            return handle_get_problem_brief(&id, req, ctx);
        }
        return HttpResponse::method_not_allowed("GET, HEAD");
    }

    if tail.contains('/') {
        return HttpResponse::error_json(404, "not found");
    }

    let id = match decode_path_segment(tail) {
        Ok(v) => v,
        Err(e) => return HttpResponse::error_json(400, &e),
    };
    match method {
        "GET" | "HEAD" => handle_get_problem(&id, req, ctx),
        "PATCH" => handle_patch_problem(&id, req, ctx),
        _ => HttpResponse::method_not_allowed("GET, HEAD, PATCH"),
    }
}
