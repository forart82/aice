use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aice_governance::{JsonValue, parse_json};
use aice_monitor::api::MonitorContext;
use aice_monitor::config::{MonitorConfig, is_loopback_host};
use aice_monitor::http::CSP_HEADER;
use aice_monitor::server::{ShutdownHandle, run_server, trigger_shutdown};
use aice_monitor::url::{decode_path_segment, has_traversal_in_path, parse_query, percent_decode};

struct TestServer {
    addr: String,
    sock_addr: SocketAddr,
    dir: PathBuf,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(seed_errors: &str, seed_gains: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "aice_monitor_test_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("errors.jsonl"), seed_errors).unwrap();
        fs::write(dir.join("gains.jsonl"), seed_gains).unwrap();
        fs::write(dir.join("routing.jsonl"), "").unwrap();

        fs::create_dir_all(dir.join("transcripts")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let sock_addr = listener.local_addr().unwrap();
        let addr = sock_addr.to_string();
        let cfg = MonitorConfig {
            host: "127.0.0.1".to_string(),
            port: sock_addr.port(),
            allow_non_loopback: false,
            telemetry_dir: dir.clone(),
            transcripts_dir: Some(dir.join("transcripts")),
        };
        let ctx = Arc::new(MonitorContext::new(cfg, addr.clone()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let handle = thread::spawn(move || {
            let _ = run_server(listener, ctx, shutdown_bg);
        });
        Self {
            addr,
            sock_addr,
            dir,
            shutdown,
            handle: Some(handle),
        }
    }

    fn raw_send(&self, payload: &[u8]) -> String {
        let mut stream = TcpStream::connect(&self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(payload).unwrap();
        stream.flush().unwrap();
        let mut buf = Vec::new();
        let _ = stream.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn request(&self, method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
        let mut req = format!(
            "{method} {target} HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
            self.addr,
            body.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        let raw = self.raw_send(req.as_bytes());
        parse_http_response(&raw)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        trigger_shutdown(&self.shutdown, self.sock_addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn parse_http_response(raw: &str) -> (u16, String, String) {
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

fn sample_errors_jsonl() -> &'static str {
    concat!(
        "{\"timestamp\":\"2026-12-10T10:00:00Z\",\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/a.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"errorMessage\":\"Line-range splice (L12) rejected (pre-write syntax validation failed) <div>bad</div>\",\"wastedInputTokens\":420}\n",
        "{\"timestamp\":1797600000000,\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/b.rs\",\"operation\":\"splice\",\"surface\":\"cli\",\"agent\":\"cli\",\"errorMessage\":\"Line-range splice (L88) rejected (pre-write syntax validation failed) <|endoftext|>\",\"wastedInputTokens\":180}\n",
        "{\"timestamp\":1797600010000,\"projectRoot\":\"/tmp/ephemeral-proj\",\"projectName\":\"ephemeral-proj\",\"filePath\":\"src/tmp.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"errorMessage\":\"File not found: $f\",\"wastedInputTokens\":50}\n",
        "{not valid json at all\n"
    )
}

fn sample_gains_jsonl() -> &'static str {
    "{\"t\":1797600000000,\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/a.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":1000,\"ac\":200,\"n1\":250,\"a1\":50,\"n2\":250,\"a2\":50,\"s\":\"mcp\",\"h\":\"abc123\"}\n"
}

#[test]
fn loopback_config_enforcement() {
    assert!(is_loopback_host("127.0.0.1"));
    assert!(is_loopback_host("::1"));
    assert!(is_loopback_host("[::1]"));
    assert!(is_loopback_host("localhost"));
    assert!(!is_loopback_host("0.0.0.0"));
    assert!(!is_loopback_host("192.168.1.10"));

    let empty_env = |_: &str| None;
    let err = MonitorConfig::from_env_and_args_with(
        vec!["--host".into(), "0.0.0.0".into()],
        &empty_env,
    );
    assert!(err.is_err());

    let ok = MonitorConfig::from_env_and_args_with(
        vec!["--host".into(), "0.0.0.0".into(), "--allow-non-loopback".into()],
        &empty_env,
    );
    assert!(ok.is_ok());

    let bad_port = MonitorConfig::from_env_and_args_with(
        vec!["--port".into(), "99999".into()],
        &empty_env,
    );
    assert!(bad_port.is_err());

    let custom_env = |k: &str| match k {
        "AICE_MONITOR_PORT" => Some("4242".to_string()),
        "AICE_MONITOR_HOST" => Some("::1".to_string()),
        _ => None,
    };
    let cfg = MonitorConfig::from_env_and_args_with(Vec::<String>::new(), &custom_env)
        .unwrap()
        .unwrap();
    assert_eq!(cfg.port, 4242);
    assert_eq!(cfg.bind_addr(), "[::1]:4242");
}

#[test]
fn url_decoding_and_traversal_guards() {
    assert_eq!(percent_decode("hello+world%21", true).unwrap(), "hello world!");
    assert_eq!(percent_decode("a+b%20c", false).unwrap(), "a+b c");
    assert!(percent_decode("%2", false).is_err());
    assert!(percent_decode("%ZZ", false).is_err());
    assert!(percent_decode("%00", false).is_err());

    let q = parse_query("root=%2Fhome%2Fuser%2Fmy+repo&status=open").unwrap();
    assert_eq!(q.get("root").map(String::as_str), Some("/home/user/my repo"));
    assert_eq!(q.get("status").map(String::as_str), Some("open"));

    assert!(has_traversal_in_path("/api/problems/../stats"));
    assert!(has_traversal_in_path("/api/problems/%2e%2e/stats"));
    assert!(has_traversal_in_path("/api/problems/foo%5cbar"));
    assert!(!has_traversal_in_path("/api/problems/err-0123456789abcdef"));

    assert!(decode_path_segment("a%2fb").is_err());
    assert!(decode_path_segment("..").is_err());
    assert_eq!(decode_path_segment("err-abc123").unwrap(), "err-abc123");
}

#[test]
fn health_static_headers_and_head() {
    let srv = TestServer::start(sample_errors_jsonl(), sample_gains_jsonl());
    let (code, head, body) = srv.request("GET", "/api/health", &[], "");
    assert_eq!(code, 200);
    assert!(head.contains("X-Content-Type-Options: nosniff"));
    assert!(head.contains("X-Frame-Options: DENY"));
    assert!(head.contains("Referrer-Policy: no-referrer"));
    assert!(head.contains(CSP_HEADER));
    let json = parse_json(&body).unwrap();
    assert_eq!(json.as_object().unwrap().get("ok").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(json.as_object().unwrap().get("service").and_then(JsonValue::as_str), Some("aice-monitor"));

    for path in ["/", "/styles.css", "/app.js"] {
        let (st, _, b) = srv.request("GET", path, &[], "");
        assert_eq!(st, 200, "static asset {path}");
        assert!(!b.is_empty());
        if path == "/" {
            assert!(!b.contains("UI assets pending merge"), "real web/index.html must be embedded");
        }
    }

    let (st, head_resp, empty_body) = srv.request("HEAD", "/api/health", &[], "");
    assert_eq!(st, 200);
    assert!(head_resp.contains("Content-Length:"));
    assert!(empty_body.is_empty());
}

#[test]
fn parser_security_edge_cases() {
    let srv = TestServer::start(sample_errors_jsonl(), sample_gains_jsonl());

    let (code, _, _) = srv.request("GET", "/api/problems/../stats", &[], "");
    assert_eq!(code, 400);
    let (code, _, _) = srv.request("GET", "/api/problems/foo%2fbar", &[], "");
    assert_eq!(code, 400);
    let (code, _, _) = srv.request("GET", "/api/problems?bad=%ZZ", &[], "");
    assert_eq!(code, 400);
    let (code, _, _) = srv.request("GET", "/nope", &[], "");
    assert_eq!(code, 404);
    let (code, head, _) = srv.request("DELETE", "/api/health", &[], "");
    assert_eq!(code, 405);
    assert!(head.contains("Allow: GET, HEAD"));

    // Oversized body rejection (413) without sending 1 MiB+
    let raw_413 = format!(
        "POST /api/problems HTTP/1.1\r\nHost: {}\r\nContent-Length: 2097152\r\nConnection: close\r\n\r\n",
        srv.addr
    );
    let (code, _, _) = parse_http_response(&srv.raw_send(raw_413.as_bytes()));
    assert_eq!(code, 413);

    // Oversized headers rejection (431)
    let huge_hdr = "X-Big: ".to_string() + &"a".repeat(40_000);
    let raw_431 = format!(
        "GET /api/health HTTP/1.1\r\nHost: {}\r\n{huge_hdr}\r\nConnection: close\r\n\r\n",
        srv.addr
    );
    let (code, _, _) = parse_http_response(&srv.raw_send(raw_431.as_bytes()));
    assert_eq!(code, 431);

    // Conflicting Content-Length (400)
    let raw_dup = format!(
        "POST /api/problems HTTP/1.1\r\nHost: {}\r\nContent-Length: 2\r\nContent-Length: 4\r\nConnection: close\r\n\r\n{{}}",
        srv.addr
    );
    let (code, _, _) = parse_http_response(&srv.raw_send(raw_dup.as_bytes()));
    assert_eq!(code, 400);

    // Chunked transfer-encoding (501)
    let raw_te = format!(
        "POST /api/problems HTTP/1.1\r\nHost: {}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n",
        srv.addr
    );
    let (code, _, _) = parse_http_response(&srv.raw_send(raw_te.as_bytes()));
    assert_eq!(code, 501);

    // DNS rebinding Host rejection (403)
    let raw_host = "GET /api/health HTTP/1.1\r\nHost: evil.example.com\r\nConnection: close\r\n\r\n";
    let (code, _, _) = parse_http_response(&srv.raw_send(raw_host.as_bytes()));
    assert_eq!(code, 403);

    // Cross-origin mutation rejection (403)
    let (code, _, _) = srv.request(
        "POST",
        "/api/problems",
        &[("Origin", "https://evil.example.com")],
        "{\"title\":\"x\"}",
    );
    assert_eq!(code, 403);

    // Malformed JSON (400)
    let (code, _, _) = srv.request("POST", "/api/problems", &[], "{bad-json");
    assert_eq!(code, 400);
}

#[test]
fn end_to_end_problems_crud_regression_projects_and_stats() {
    let srv = TestServer::start(sample_errors_jsonl(), sample_gains_jsonl());

    // Invalid filter enum params -> 400
    assert_eq!(srv.request("GET", "/api/problems?status=bogus", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/problems?window=99y", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/problems?sort=invalid", &[], "").0, 400);

    // List all (corrupt JSONL line ignored, ephemeral hidden)
    let (code, _, body) = srv.request("GET", "/api/problems?hide_ephemeral=1&q=syntax", &[], "");
    assert_eq!(code, 200);
    let val = parse_json(&body).unwrap();
    let root_obj = val.as_object().unwrap();
    assert!(root_obj.get("counts").is_some());
    assert!(root_obj.get("facets").is_some());
    let problems = root_obj.get("problems").and_then(JsonValue::as_array).unwrap();
    assert!(!problems.is_empty());
    let first_id = problems
        .iter()
        .find_map(|p| {
            let obj = p.as_object()?;
            let id = obj.get("id").and_then(JsonValue::as_str)?;
            let (_, _, db) = srv.request("GET", &format!("/api/problems/{id}"), &[], "");
            if db.contains("<div>bad</div>") {
                Some(id.to_string())
            } else {
                None
            }
        })
        .expect("should find problem containing <div>bad</div>");

    // Detail + brief.md
    let (code, _, detail_body) = srv.request("GET", &format!("/api/problems/{first_id}"), &[], "");
    assert_eq!(code, 200);
    let detail_json = parse_json(&detail_body).unwrap();
    let detail_obj = detail_json.as_object().unwrap();
    assert!(detail_obj.get("summary").is_some());
    assert!(detail_obj.get("recentOccurrences").is_some());
    assert!(detail_body.contains("<div>bad</div>"));

    let (code, brief_head, brief_body) = srv.request("GET", &format!("/api/problems/{first_id}/brief.md"), &[], "");
    assert_eq!(code, 200);
    assert!(brief_head.contains("text/markdown; charset=utf-8"));
    assert!(brief_body.contains(&first_id));

    // PATCH -> solved (returns { ok, summary })
    let (code, _, patched) = srv.request(
        "PATCH",
        &format!("/api/problems/{first_id}"),
        &[],
        "{\"status\":\"solved\",\"resolutionNote\":\"Fixed syntax guard\",\"fixedInVersion\":\"0.9.60\"}",
    );
    assert_eq!(code, 200);
    let patched_json = parse_json(&patched).unwrap();
    let patched_summary = patched_json.as_object().unwrap().get("summary").and_then(JsonValue::as_object).unwrap();
    assert_eq!(patched_summary.get("status").and_then(JsonValue::as_str), Some("solved"));

    // PATCH invalid status -> 400, unknown id -> 404
    let (code, _, _) = srv.request("PATCH", &format!("/api/problems/{first_id}"), &[], "{\"status\":\"bogus\"}");
    assert_eq!(code, 400);
    let (code, _, _) = srv.request("PATCH", "/api/problems/does-not-exist", &[], "{\"status\":\"solved\"}");
    assert_eq!(code, 404);

    // Auto-reopen on regression: append newer matching error event (ts far in future)
    let future_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    let regressed_line = format!(
        "{{\"timestamp\":{future_ts},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/c.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"errorMessage\":\"Line-range splice (L99) rejected (pre-write syntax validation failed) <div>bad</div>\",\"wastedInputTokens\":200,\"aiceVersion\":\"0.9.61\"}}\n"
    );
    let mut errors_buf = fs::read_to_string(srv.dir.join("errors.jsonl")).unwrap();
    errors_buf.push_str(&regressed_line);
    fs::write(srv.dir.join("errors.jsonl"), errors_buf).unwrap();

    let (code, _, after_reg) = srv.request("GET", &format!("/api/problems/{first_id}"), &[], "");
    assert_eq!(code, 200);
    let reg_json = parse_json(&after_reg).unwrap();
    let reg_sum = reg_json.as_object().unwrap().get("summary").and_then(JsonValue::as_object).unwrap();
    assert_eq!(reg_sum.get("status").and_then(JsonValue::as_str), Some("open"));
    assert_eq!(reg_sum.get("regressed").and_then(JsonValue::as_bool), Some(true));

    // POST manual problem with XSS metacharacters
    let (code, _, created) = srv.request(
        "POST",
        "/api/problems",
        &[],
        "{\"title\":\"Manual <script>alert(1)</script>\",\"projectRoot\":\"/repo/alpha\",\"description\":\"Investigate\"}",
    );
    assert_eq!(code, 201);
    let created_json = parse_json(&created).unwrap();
    let created_summary = created_json.as_object().unwrap().get("summary").and_then(JsonValue::as_object).unwrap();
    assert_eq!(created_summary.get("kind").and_then(JsonValue::as_str), Some("manual"));

    // Projects & detail & stats
    let (code, _, proj_body) = srv.request("GET", "/api/projects", &[], "");
    assert_eq!(code, 200);
    assert!(proj_body.contains("/repo/alpha"));

    let (code, _, pd_body) = srv.request("GET", "/api/projects/detail?root=%2Frepo%2Falpha", &[], "");
    assert_eq!(code, 200);
    let pd_json = parse_json(&pd_body).unwrap();
    assert!(pd_json.as_object().unwrap().get("overview").is_some());
    assert!(pd_json.as_object().unwrap().get("topCauses").is_some());
    assert_eq!(srv.request("GET", "/api/projects/detail?root=%2Fno%2Fsuch%2Fproject", &[], "").0, 404);
    assert_eq!(srv.request("GET", "/api/projects/detail?root=..%2Fetc", &[], "").0, 400);

    let (code, _, stats_body) = srv.request("GET", "/api/stats", &[], "");
    assert_eq!(code, 200);
    let stats_json = parse_json(&stats_body).unwrap();
    let stats_obj = stats_json.as_object().unwrap();
    assert!(stats_obj.get("globalGain").is_some());
    assert!(stats_obj.get("problemCounts").is_some());
    assert!(stats_obj.get("topCategories").is_some());
    assert!(stats_obj.get("anomalies").is_some());
    assert!(stats_obj.get("projects").is_some());

    // Verify consistent hide_ephemeral=true default on /api/projects and /api/stats,
    // and ?hide_ephemeral=0 includes /tmp/ephemeral-proj.
    let (_, _, proj_default) = srv.request("GET", "/api/projects", &[], "");
    let (_, _, proj_all) = srv.request("GET", "/api/projects?hide_ephemeral=0", &[], "");
    assert!(!proj_default.contains("/tmp/ephemeral-proj"));
    assert!(proj_all.contains("/tmp/ephemeral-proj"));

    let (_, _, stats_all) = srv.request("GET", "/api/stats?hide_ephemeral=0", &[], "");
    let stats_def_projects = stats_obj
        .get("projects")
        .and_then(JsonValue::as_array)
        .unwrap();
    let stats_all_json = parse_json(&stats_all).unwrap();
    let stats_all_projects = stats_all_json
        .as_object()
        .unwrap()
        .get("projects")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert!(
        !stats_def_projects
            .iter()
            .any(|p| p.as_object().and_then(|o| o.get("projectRoot")).and_then(JsonValue::as_str) == Some("/tmp/ephemeral-proj")),
        "default /api/stats projects must hide ephemeral"
    );
    assert!(
        stats_all_projects
            .iter()
            .any(|p| p.as_object().and_then(|o| o.get("projectRoot")).and_then(JsonValue::as_str) == Some("/tmp/ephemeral-proj")),
        "/api/stats?hide_ephemeral=0 projects must include ephemeral"
    );
}

#[test]
fn real_live_telemetry_snapshot_read_only_smoke() {
    let Ok(home) = std::env::var("HOME") else { return };
    let live_dir = PathBuf::from(home).join(".aice").join("telemetry");
    let live_errors = live_dir.join("errors.jsonl");
    if !live_errors.is_file() {
        return;
    }
    let errs = fs::read_to_string(&live_errors).unwrap_or_default();
    let gains = fs::read_to_string(live_dir.join("gains.jsonl")).unwrap_or_default();
    let srv = TestServer::start(&errs, &gains);
    if live_dir.join("routing.jsonl").is_file() {
        let _ = fs::copy(live_dir.join("routing.jsonl"), srv.dir.join("routing.jsonl"));
    }

    // Cold prime
    let (code, _, problems_body) = srv.request("GET", "/api/problems?hide_ephemeral=0&window=all", &[], "");
    assert_eq!(code, 200);
    let parsed = parse_json(&problems_body).unwrap();
    let arr = parsed.as_object().unwrap().get("problems").and_then(JsonValue::as_array).unwrap();
    assert!(!arr.is_empty(), "live telemetry snapshot should yield grouped problems");

    // Warm single-request latency (< 500ms) & 4 parallel requests (< 1500ms total)
    let t0 = std::time::Instant::now();
    let (st_code, _, st_body) = srv.request("GET", "/api/stats", &[], "");
    let warm_stats_ms = t0.elapsed().as_millis();
    assert_eq!(st_code, 200);
    assert!(parse_json(&st_body).is_ok());
    assert!(warm_stats_ms < 500, "warm /api/stats took {warm_stats_ms}ms (expected < 500ms)");

    let t_par = std::time::Instant::now();
    let addr = srv.addr.clone();
    let par_handles: Vec<_> = (0..4)
        .map(|i| {
            let addr = addr.clone();
            let path = if i % 2 == 0 { "/api/problems" } else { "/api/stats" };
            thread::spawn(move || {
                let mut stream = TcpStream::connect(&addr).unwrap();
                let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
                stream.write_all(req.as_bytes()).unwrap();
                let mut buf = String::new();
                stream.read_to_string(&mut buf).unwrap();
                assert!(buf.starts_with("HTTP/1.1 200 OK"), "{path} failed");
            })
        })
        .collect();
    for h in par_handles {
        h.join().unwrap();
    }
    let par_ms = t_par.elapsed().as_millis();
    assert!(par_ms < 1500, "4 parallel warm reads took {par_ms}ms (expected < 1500ms)");

    let (pr_code, _, pr_body) = srv.request("GET", "/api/projects", &[], "");
    assert_eq!(pr_code, 200);
    assert!(parse_json(&pr_body).is_ok());
}

#[test]
fn concurrent_requests_succeed() {
    let srv = TestServer::start(sample_errors_jsonl(), sample_gains_jsonl());
    let addr = srv.addr.clone();
    let handles: Vec<_> = (0..12)
        .map(|_| {
            let addr = addr.clone();
            thread::spawn(move || {
                let mut stream = TcpStream::connect(&addr).unwrap();
                let req = format!("GET /api/stats HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
                stream.write_all(req.as_bytes()).unwrap();
                let mut buf = String::new();
                stream.read_to_string(&mut buf).unwrap();
                assert!(buf.starts_with("HTTP/1.1 200 OK"));
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn blocking_accept_has_zero_busy_poll_and_fast_graceful_shutdown() {
    let server_src = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/server.rs"))
        .expect("read src/server.rs");
    assert!(
        !server_src.contains("set_nonblocking(true)"),
        "server.rs must use blocking accept(), not set_nonblocking(true)"
    );
    assert!(
        !server_src.contains("thread::sleep"),
        "server.rs must not busy-poll with thread::sleep"
    );

    let mut srv = TestServer::start(sample_errors_jsonl(), sample_gains_jsonl());
    let (code, _, _) = srv.request("GET", "/api/health", &[], "");
    assert_eq!(code, 200);

    let handle_ctrl = ShutdownHandle::new(Arc::clone(&srv.shutdown), srv.sock_addr);
    assert_eq!(handle_ctrl.bound_addr(), srv.sock_addr);
    assert!(!handle_ctrl.is_requested());

    let t0 = Instant::now();
    handle_ctrl.trigger();
    assert!(handle_ctrl.is_requested());
    let handle = srv.handle.take().expect("server thread handle");
    handle.join().expect("server thread exited cleanly");
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(
        elapsed_ms < 200,
        "graceful shutdown took {elapsed_ms}ms (expected < 200ms via loopback unblock)"
    );
}

#[test]
fn startup_background_cache_warmup_primes_first_request() {
    let srv = TestServer::start(sample_errors_jsonl(), sample_gains_jsonl());
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut warmed = false;
    while Instant::now() < deadline {
        let (code, _, body) = srv.request("GET", "/api/health", &[], "");
        assert_eq!(code, 200);
        let json = parse_json(&body).unwrap();
        if json
            .as_object()
            .and_then(|o| o.get("cacheWarmed"))
            .and_then(JsonValue::as_bool)
            == Some(true)
        {
            warmed = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(warmed, "background warmup thread did not set cacheWarmed=true on startup");

    let t0 = Instant::now();
    let (code, _, body) = srv.request("GET", "/api/problems", &[], "");
    let first_ms = t0.elapsed().as_millis();
    assert_eq!(code, 200);
    assert!(parse_json(&body).is_ok());
    assert!(
        first_ms < 20,
        "very first /api/problems after background warmup took {first_ms}ms (expected < 20ms)"
    );
}

#[test]
fn problem_detail_pagination_and_filter_validation() {
    let mut multi_errors = String::new();
    for i in 0..65u64 {
        let (root, name) = if i < 60 {
            ("/repo/alpha", "alpha")
        } else {
            ("/repo/beta", "beta")
        };
        multi_errors.push_str(&format!(
            "{{\"timestamp\":{},\"projectRoot\":\"{root}\",\"projectName\":\"{name}\",\"filePath\":\"src/f{i}.rs\",\"operation\":\"splice\",\"surface\":\"cli\",\"agent\":\"cli\",\"errorMessage\":\"Line-range splice (L{i}) rejected (pre-write syntax validation failed) occ-{i}\",\"wastedInputTokens\":100}}\n",
            1797600000000u64 + i * 1000
        ));
    }
    let srv = TestServer::start(&multi_errors, sample_gains_jsonl());
    let (code, _, list_body) = srv.request("GET", "/api/problems", &[], "");
    assert_eq!(code, 200);
    let list_json = parse_json(&list_body).unwrap();
    let list_obj = list_json.as_object().unwrap();
    assert!(list_obj.get("historyCoverage").is_some(), "/api/problems must include historyCoverage");
    assert!(list_obj.get("systemHealth").is_some(), "/api/problems must include systemHealth");
    let id = list_obj
        .get("problems")
        .and_then(JsonValue::as_array)
        .unwrap()[0]
        .as_object()
        .unwrap()
        .get("id")
        .and_then(JsonValue::as_str)
        .unwrap()
        .to_string();

    // Full pagination beyond 50 occurrences via get_problem_detail_paged
    let (c0, _, b0) = srv.request("GET", &format!("/api/problems/{id}?offset=0&limit=50"), &[], "");
    assert_eq!(c0, 200);
    let j0 = parse_json(&b0).unwrap();
    let obj0 = j0.as_object().unwrap();
    let o0 = obj0.get("recentOccurrences").and_then(JsonValue::as_array).unwrap();
    assert_eq!(o0.len(), 50);
    assert_eq!(obj0.get("totalOccurrences").and_then(JsonValue::as_u64), Some(65));
    assert_eq!(obj0.get("offset").and_then(JsonValue::as_u64), Some(0));
    assert_eq!(obj0.get("limit").and_then(JsonValue::as_u64), Some(50));
    assert_eq!(obj0.get("hasMore").and_then(JsonValue::as_bool), Some(true));

    let (c1, _, b1) = srv.request("GET", &format!("/api/problems/{id}?offset=50&limit=50"), &[], "");
    assert_eq!(c1, 200);
    let j1 = parse_json(&b1).unwrap();
    let obj1 = j1.as_object().unwrap();
    let o1 = obj1.get("recentOccurrences").and_then(JsonValue::as_array).unwrap();
    assert_eq!(o1.len(), 15, "second page should return remaining 15 occurrences beyond 50");
    assert_eq!(obj1.get("offset").and_then(JsonValue::as_u64), Some(50));
    assert_eq!(obj1.get("hasMore").and_then(JsonValue::as_bool), Some(false));
    let ts0 = o0[0].as_object().unwrap().get("timestampMs").and_then(JsonValue::as_u64);
    let ts1 = o1[0].as_object().unwrap().get("timestampMs").and_then(JsonValue::as_u64);
    assert_ne!(ts0, ts1, "page 1 must not duplicate page 0 occurrences");

    let (c2, _, b2) = srv.request("GET", &format!("/api/problems/{id}?offset=100&limit=50"), &[], "");
    assert_eq!(c2, 200);
    let j2 = parse_json(&b2).unwrap();
    let obj2 = j2.as_object().unwrap();
    let o2 = obj2.get("recentOccurrences").and_then(JsonValue::as_array).unwrap();
    assert!(o2.is_empty());
    assert_eq!(obj2.get("hasMore").and_then(JsonValue::as_bool), Some(false));

    // Filter passthrough scopes occurrences cleanly to /repo/beta (5 occurrences)
    let (cf, _, bf) = srv.request(
        "GET",
        &format!("/api/problems/{id}?offset=0&limit=50&project=%2Frepo%2Fbeta&window=all&hide_ephemeral=1"),
        &[],
        "",
    );
    assert_eq!(cf, 200);
    let jf = parse_json(&bf).unwrap();
    let objf = jf.as_object().unwrap();
    assert_eq!(objf.get("totalOccurrences").and_then(JsonValue::as_u64), Some(5));
    assert_eq!(objf.get("hasMore").and_then(JsonValue::as_bool), Some(false));

    // Stats endpoint exposes honestDistribution, historyCoverage, and systemHealth
    let (cs, _, bs) = srv.request("GET", "/api/stats", &[], "");
    assert_eq!(cs, 200);
    let js = parse_json(&bs).unwrap();
    let objs = js.as_object().unwrap();
    let hd = objs.get("honestDistribution").and_then(JsonValue::as_object).expect("honestDistribution");
    assert!(hd.get("medianDeltaCl100k").is_some());
    assert!(hd.get("losingCallsPct").is_some());
    assert!(hd.get("top50OutlierSharePct").is_some());
    assert!(objs.get("historyCoverage").is_some());
    assert!(objs.get("systemHealth").is_some());

    // Hostile / invalid pagination & filter params MUST fail with 400
    for bad_qs in ["offset=-1", "offset=abc", "limit=0", "limit=abc", "window=99y"] {
        let (bad_code, _, _) = srv.request("GET", &format!("/api/problems/{id}?{bad_qs}"), &[], "");
        assert_eq!(bad_code, 400, "expected 400 for ?{bad_qs}");
    }
}

#[test]
fn ui_assets_anti_illusion_and_new_detectors_static_contract() {
    let srv = TestServer::start(sample_errors_jsonl(), sample_gains_jsonl());
    let (st_html, _, html) = srv.request("GET", "/", &[], "");
    assert_eq!(st_html, 200);
    assert!(
        !html.contains("id=\"tab-open-count\">0<"),
        "cold-start hardcoded 0 in tab-open-count must be replaced with ellipsis"
    );
    for needle in [
        "id=\"history-coverage-banner\"",
        "id=\"system-health-banner\"",
        "id=\"stats-honest-card\"",
        "id=\"btn-load-more-occ\"",
        "problem-skeleton-row",
    ] {
        assert!(html.contains(needle), "index.html missing {needle}");
    }
    assert!(!html.contains("http://") && !html.contains("https://"), "index.html must contain zero external URLs");

    let (st_js, _, js) = srv.request("GET", "/app.js", &[], "");
    assert_eq!(st_js, 200);
    for detector in [
        "cli_output_spill",
        "hook_denial_storm",
        "hook_forced_help_turn",
        "swarm_no_mcp_cli_fallback",
        "sliced_read_framing_bloat",
        "cli_command_timeout_bg",
        "disabled_project_turn1_trap",
        "config_and_rule_health",
        "honestDistribution",
        "historyCoverage",
        "systemHealth",
    ] {
        assert!(js.contains(detector), "app.js missing {detector}");
    }
    assert!(!js.contains("http://") && !js.contains("https://"), "app.js must contain zero external URLs");
}
