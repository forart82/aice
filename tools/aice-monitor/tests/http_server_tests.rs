use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aice_governance::{JsonValue, parse_json};
use aice_monitor::api::MonitorContext;
use aice_monitor::config::{MonitorConfig, is_loopback_host};
use aice_monitor::http::CSP_HEADER;
use aice_monitor::server::run_server;
use aice_monitor::url::{decode_path_segment, has_traversal_in_path, parse_query, percent_decode};

struct TestServer {
    addr: String,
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

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let cfg = MonitorConfig {
            host: "127.0.0.1".to_string(),
            port: listener.local_addr().unwrap().port(),
            allow_non_loopback: false,
            telemetry_dir: dir.clone(),
            transcripts_dir: None,
        };
        let ctx = Arc::new(MonitorContext::new(cfg, addr.clone()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let handle = thread::spawn(move || {
            let _ = run_server(listener, ctx, shutdown_bg);
        });
        Self {
            addr,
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
        self.shutdown.store(true, Ordering::Relaxed);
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
fn end_to_end_problems_crud_filters_projects_and_stats() {
    let srv = TestServer::start(sample_errors_jsonl(), sample_gains_jsonl());

    // List all (corrupt JSONL line ignored)
    let (code, _, body) = srv.request("GET", "/api/problems?hide_ephemeral=1&q=syntax", &[], "");
    assert_eq!(code, 200);
    let val = parse_json(&body).unwrap();
    let problems = val.as_object().unwrap().get("problems").and_then(JsonValue::as_array).unwrap();
    assert_eq!(problems.len(), 1);
    let first_id = problems[0].as_object().unwrap().get("id").and_then(JsonValue::as_str).unwrap().to_string();

    // Detail + brief.md
    let (code, _, detail_body) = srv.request("GET", &format!("/api/problems/{first_id}"), &[], "");
    assert_eq!(code, 200);
    assert!(detail_body.contains("<div>bad</div>")); // valid JSON-escaped string

    let (code, brief_head, brief_body) = srv.request("GET", &format!("/api/problems/{first_id}/brief.md"), &[], "");
    assert_eq!(code, 200);
    assert!(brief_head.contains("text/markdown; charset=utf-8"));
    assert!(brief_body.contains(&first_id));

    // PATCH -> solved
    let (code, _, patched) = srv.request(
        "PATCH",
        &format!("/api/problems/{first_id}"),
        &[],
        "{\"status\":\"solved\",\"resolutionNote\":\"Fixed syntax guard\",\"fixedInVersion\":\"0.9.61\"}",
    );
    assert_eq!(code, 200);
    assert!(patched.contains("\"status\":\"solved\""));

    // PATCH invalid status -> 400, unknown id -> 404
    let (code, _, _) = srv.request("PATCH", &format!("/api/problems/{first_id}"), &[], "{\"status\":\"bogus\"}");
    assert_eq!(code, 400);
    let (code, _, _) = srv.request("PATCH", "/api/problems/does-not-exist", &[], "{\"status\":\"solved\"}");
    assert_eq!(code, 404);

    // POST manual problem with XSS metacharacters
    let (code, _, created) = srv.request(
        "POST",
        "/api/problems",
        &[],
        "{\"title\":\"Manual <script>alert(1)</script>\",\"projectRoot\":\"/repo/alpha\",\"description\":\"Investigate\"}",
    );
    assert_eq!(code, 201);
    let created_json = parse_json(&created).unwrap();
    assert_eq!(
        created_json.as_object().unwrap().get("problem").and_then(JsonValue::as_object).unwrap().get("kind").and_then(JsonValue::as_str),
        Some("manual")
    );

    // Projects & detail & stats
    let (code, _, proj_body) = srv.request("GET", "/api/projects", &[], "");
    assert_eq!(code, 200);
    assert!(proj_body.contains("/repo/alpha"));

    let (code, _, pd_body) = srv.request("GET", "/api/projects/detail?root=%2Frepo%2Falpha", &[], "");
    assert_eq!(code, 200);
    assert!(pd_body.contains("\"operations\":1"));

    let (code, _, stats_body) = srv.request("GET", "/api/stats", &[], "");
    assert_eq!(code, 200);
    assert!(stats_body.contains("\"solved\":1"));
    assert!(stats_body.contains("\"gains\":1"));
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
