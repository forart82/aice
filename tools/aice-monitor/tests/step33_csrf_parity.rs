//! Step 33_03: Monitor CSRF origin parity tests for POST /api/problems and PATCH /api/problems/:id.
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use aice_governance::{JsonValue, parse_json};
use aice_monitor::api::MonitorContext;
use aice_monitor::config::MonitorConfig;
use aice_monitor::http::HttpRequest;
use aice_monitor::router::route_request;
use aice_monitor::server::{run_server, trigger_shutdown};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct CsrfServer {
    addr: String,
    sock_addr: SocketAddr,
    dir: PathBuf,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl CsrfServer {
    fn start() -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aice_monitor_s33_csrf_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("transcripts")).unwrap();
        fs::write(
            dir.join("errors.jsonl"),
            "{\"timestamp\":1798030000000,\"projectRoot\":\"/repo/demo\",\"projectName\":\"demo\",\"filePath\":\"src/a.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"errorMessage\":\"Line-range splice (L12) rejected (pre-write syntax validation failed)\",\"wastedInputTokens\":120,\"aiceVersion\":\"0.9.65\"}\n",
        )
        .unwrap();
        fs::write(dir.join("gains.jsonl"), "").unwrap();
        fs::write(dir.join("routing.jsonl"), "").unwrap();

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

    fn request_with_host(
        &self,
        method: &str,
        target: &str,
        host: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let mut req = format!(
            "{method} {target} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        let mut stream = TcpStream::connect(&self.addr).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut buf = Vec::new();
        let _ = stream.read_to_end(&mut buf);
        let raw = String::from_utf8_lossy(&buf).into_owned();
        let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head.to_string(), resp_body.to_string())
    }

    fn request(&self, method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
        self.request_with_host(method, target, &self.addr, headers, body)
    }
}

impl Drop for CsrfServer {
    fn drop(&mut self) {
        trigger_shutdown(&self.shutdown, self.sock_addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn s33_csrf_origin_parity_on_create_and_patch_problems() {
    let srv = CsrfServer::start();
    let (code, _, list_body) = srv.request("GET", "/api/problems", &[], "");
    assert_eq!(code, 200);
    let parsed = parse_json(&list_body).unwrap();
    let problems = parsed.as_object().unwrap().get("problems").and_then(JsonValue::as_array).unwrap();
    assert_eq!(problems.len(), 1);
    let problem_id = problems[0]
        .as_object()
        .unwrap()
        .get("id")
        .and_then(JsonValue::as_str)
        .unwrap()
        .to_string();
    let patch_path = format!("/api/problems/{problem_id}");
    let port = srv.sock_addr.port();
    let wrong_port = if port == 9999 { 9998 } else { 9999 };
    let wrong_port_origin = format!("http://127.0.0.1:{wrong_port}");
    let wrong_port_ref = format!("http://127.0.0.1:{wrong_port}/pwn");
    let localhost_same_port = format!("http://localhost:{port}");

    let create_body = "{\"title\":\"CSRF probe\",\"projectRoot\":\"/repo/demo\"}";
    let patch_body = "{\"status\":\"solved\",\"resolutionNote\":\"csrf\"}";

    // 1. Hostile CSRF vectors MUST ALL return 403 on BOTH POST /api/problems and PATCH /api/problems/:id
    let hostile_headers: Vec<(&str, &str, &str)> = vec![
        ("Origin", "https://evil.example", "cross-origin"),
        ("Origin", &wrong_port_origin, "cross-port loopback"),
        ("Origin", &localhost_same_port, "mismatched loopback host"),
        ("Origin", "null", "opaque null origin"),
        ("Referer", "https://evil.example/attack.html", "cross-origin referer"),
        ("Referer", &wrong_port_ref, "cross-port loopback referer"),
    ];
    for (hdr, val, label) in &hostile_headers {
        let (c_post, _, b_post) = srv.request("POST", "/api/problems", &[(hdr, val)], create_body);
        assert_eq!(
            c_post, 403,
            "POST /api/problems must reject {label} ({hdr}: {val}), got {c_post} body={b_post}"
        );
        let (c_patch, _, b_patch) = srv.request("PATCH", &patch_path, &[(hdr, val)], patch_body);
        assert_eq!(
            c_patch, 403,
            "PATCH /api/problems/:id must reject {label} ({hdr}: {val}), got {c_patch} body={b_patch}"
        );
    }

    // Verify ZERO state mutation after all 12 hostile attacks
    let (_, _, list_after_attacks) = srv.request("GET", "/api/problems", &[], "");
    let after_parsed = parse_json(&list_after_attacks).unwrap();
    let after_arr = after_parsed
        .as_object()
        .unwrap()
        .get("problems")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(after_arr.len(), 1, "hostile POST must never create problems");
    assert_eq!(
        after_arr[0].as_object().unwrap().get("status").and_then(JsonValue::as_str),
        Some("open"),
        "hostile PATCH must never mutate problem status"
    );

    // 2. Positive controls: absent Origin (CLI/curl), exact 127.0.0.1:<port>, exact localhost:<port>, same-origin Referer
    let (c_cli_post, _, _) = srv.request("POST", "/api/problems", &[], create_body);
    assert_eq!(c_cli_post, 201, "absent Origin (CLI/curl) POST must succeed");

    let exact_ip_origin = format!("http://127.0.0.1:{port}");
    let (c_ip_post, _, _) = srv.request(
        "POST",
        "/api/problems",
        &[("Origin", &exact_ip_origin)],
        "{\"title\":\"Exact IP origin\",\"projectRoot\":\"/repo/demo\"}",
    );
    assert_eq!(c_ip_post, 201, "exact 127.0.0.1:<port> Origin POST must succeed");

    let localhost_host = format!("localhost:{port}");
    let (c_lh_post, _, _) = srv.request_with_host(
        "POST",
        "/api/problems",
        &localhost_host,
        &[("Origin", &localhost_same_port)],
        "{\"title\":\"Exact localhost origin\",\"projectRoot\":\"/repo/demo\"}",
    );
    assert_eq!(c_lh_post, 201, "exact localhost:<port> Origin POST must succeed");

    let exact_ip_ref = format!("http://127.0.0.1:{port}/?tab=problems");
    let (c_ref_patch, _, b_ref) = srv.request(
        "PATCH",
        &patch_path,
        &[("Referer", &exact_ip_ref)],
        "{\"status\":\"solved\",\"resolutionNote\":\"referer ok\"}",
    );
    assert_eq!(c_ref_patch, 200, "exact same-origin Referer PATCH must succeed: {b_ref}");

    let (c_ip_patch, _, b_ip) = srv.request(
        "PATCH",
        &patch_path,
        &[("Origin", &exact_ip_origin)],
        "{\"status\":\"open\"}",
    );
    assert_eq!(c_ip_patch, 200, "exact 127.0.0.1:<port> Origin PATCH must succeed: {b_ip}");

    let (c_lh_patch, _, b_lh) = srv.request_with_host(
        "PATCH",
        &patch_path,
        &localhost_host,
        &[("Origin", &localhost_same_port)],
        "{\"status\":\"solved\",\"resolutionNote\":\"verified\"}",
    );
    assert_eq!(c_lh_patch, 200, "exact localhost:<port> Origin PATCH must succeed: {b_lh}");

    let (c_cli_patch, _, _) = srv.request(
        "PATCH",
        &patch_path,
        &[],
        "{\"status\":\"open\"}",
    );
    assert_eq!(c_cli_patch, 200, "absent Origin (CLI/curl) PATCH must succeed");
}

#[test]
fn s33_csrf_handler_layer_rejects_cross_origin_even_without_http_layer() {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "aice_monitor_s33_direct_{}_{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("transcripts")).unwrap();
    fs::write(dir.join("errors.jsonl"), "").unwrap();
    fs::write(dir.join("gains.jsonl"), "").unwrap();
    fs::write(dir.join("routing.jsonl"), "").unwrap();

    let cfg = MonitorConfig {
        host: "127.0.0.1".to_string(),
        port: 3131,
        allow_non_loopback: true,
        telemetry_dir: dir.clone(),
        transcripts_dir: Some(dir.join("transcripts")),
    };
    let ctx = MonitorContext::new(cfg, "127.0.0.1:3131".to_string());

    for (method, path, origin) in [
        ("POST", "/api/problems", "https://evil.example"),
        ("POST", "/api/problems", "http://127.0.0.1:9999"),
        ("PATCH", "/api/problems/p_dummy", "https://evil.example"),
        ("PATCH", "/api/problems/p_dummy", "http://127.0.0.1:9999"),
    ] {
        let mut headers = BTreeMap::new();
        headers.insert("host".to_string(), "127.0.0.1:3131".to_string());
        headers.insert("origin".to_string(), origin.to_string());
        let req = HttpRequest {
            method: method.to_string(),
            raw_path: path.to_string(),
            query: BTreeMap::new(),
            headers,
            body: b"{}".to_vec(),
        };
        let resp = route_request(&req, &ctx);
        assert_eq!(
            resp.status, 403,
            "direct handler {method} {path} with Origin={origin} must return 403"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
