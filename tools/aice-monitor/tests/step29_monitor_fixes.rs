use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aice_governance::{JsonValue, parse_json};
use aice_monitor::api::MonitorContext;
use aice_monitor::config::MonitorConfig;
use aice_monitor::server::{run_server, trigger_shutdown};

struct Step29Server {
    addr: String,
    sock_addr: SocketAddr,
    dir: PathBuf,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Step29Server {
    fn start(errors: &str, gains: &str, routing: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "aice_monitor_s29_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(dir.join("transcripts")).unwrap();
        fs::write(dir.join("errors.jsonl"), errors).unwrap();
        fs::write(dir.join("gains.jsonl"), gains).unwrap();
        fs::write(dir.join("routing.jsonl"), routing).unwrap();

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

    fn request(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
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

        let mut stream = TcpStream::connect(&self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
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
}

impl Drop for Step29Server {
    fn drop(&mut self) {
        trigger_shutdown(&self.shutdown, self.sock_addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
fn version_and_since_filtering_on_problems_and_stats() {
    let now = now_ms();
    let old_ts = now.saturating_sub(15 * 86_400_000);
    let mid_ts = now.saturating_sub(2 * 86_400_000);
    let recent_ts = now.saturating_sub(60_000);

    let errors = format!(
        concat!(
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/old.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Hunk search block not found in src/old.rs\",\"wastedInputTokens\":300}}\n",
            "{{\"timestamp\":{mid},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/mid.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.61\",\"errorMessage\":\"Path not found: src/mid.rs\",\"wastedInputTokens\":150}}\n",
            "{{\"timestamp\":{rec},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/new.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Line-range splice (L10) rejected (pre-write syntax validation failed) new-v62\",\"wastedInputTokens\":250}}\n",
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/legacy.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"errorMessage\":\"Target path does not exist: src/legacy.rs\",\"wastedInputTokens\":90}}\n",
            "{{\"timestamp\":{rec},\"projectRoot\":\"/tmp/ephem-stats\",\"projectName\":\"ephem-stats\",\"filePath\":\"src/tmp.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Path not found: src/tmp.rs\",\"wastedInputTokens\":50}}\n"
        ),
        old = old_ts,
        mid = mid_ts,
        rec = recent_ts,
    );

    let gains = format!(
        concat!(
            "{{\"t\":{old},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/old.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":4000,\"ac\":500,\"n1\":1000,\"a1\":125,\"n2\":1000,\"a2\":125,\"s\":\"mcp\",\"v\":\"0.9.60\",\"h\":\"h1\"}}\n",
            "{{\"t\":{mid},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/mid.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":4000,\"ac\":500,\"n1\":1000,\"a1\":125,\"n2\":1000,\"a2\":125,\"s\":\"mcp\",\"v\":\"0.9.61\",\"h\":\"h2\"}}\n",
            "{{\"t\":{rec},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/new.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":8000,\"ac\":600,\"n1\":2000,\"a1\":150,\"n2\":2000,\"a2\":150,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"h3\"}}\n",
            "{{\"t\":{rec},\"r\":\"/tmp/ephem-stats\",\"p\":\"ephem-stats\",\"f\":\"src/tmp.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":2000,\"ac\":200,\"n1\":500,\"a1\":50,\"n2\":500,\"a2\":50,\"s\":\"cli\",\"v\":\"0.9.62\",\"h\":\"h4\"}}\n"
        ),
        old = old_ts,
        mid = mid_ts,
        rec = recent_ts,
    );

    let srv = Step29Server::start(&errors, &gains, "");

    // /api/problems?version=0.9.62 isolates v0.9.62 and exposes availableVersions
    let (code, _, body_v62) = srv.request("GET", "/api/problems?version=0.9.62", &[], "");
    assert_eq!(code, 200);
    let j62 = parse_json(&body_v62).unwrap();
    let o62 = j62.as_object().unwrap();
    let avail = o62
        .get("availableVersions")
        .and_then(JsonValue::as_array)
        .expect("availableVersions array");
    let avail_strs: Vec<&str> = avail.iter().filter_map(JsonValue::as_str).collect();
    assert_eq!(avail_strs, vec!["0.9.62", "0.9.61", "0.9.60"]);
    let probs62 = o62.get("problems").and_then(JsonValue::as_array).unwrap();
    assert_eq!(probs62.len(), 1, "only 1 real problem on v0.9.62: {body_v62}");
    let p0 = probs62[0].as_object().unwrap();
    assert_eq!(
        p0.get("versionsSeen").and_then(JsonValue::as_array).unwrap()[0].as_str(),
        Some("0.9.62")
    );

    // /api/problems?version=unversioned isolates legacy untagged row
    let (code, _, body_unv) = srv.request("GET", "/api/problems?version=unversioned", &[], "");
    assert_eq!(code, 200);
    let junv = parse_json(&body_unv).unwrap();
    let probs_unv = junv
        .as_object()
        .unwrap()
        .get("problems")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(probs_unv.len(), 1, "expected 1 unversioned problem: {body_unv}");

    // /api/problems?since_ms=<recent - 5000> isolates only recent events
    let since = recent_ts.saturating_sub(5_000);
    let (code, _, body_since) =
        srv.request("GET", &format!("/api/problems?since_ms={since}"), &[], "");
    assert_eq!(code, 200);
    let jsince = parse_json(&body_since).unwrap();
    assert_eq!(
        jsince
            .as_object()
            .unwrap()
            .get("problems")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len(),
        1
    );

    // /api/stats?version=0.9.62 filters totalOperations and honestDistribution cleanly
    let (code, _, st_all) = srv.request("GET", "/api/stats", &[], "");
    assert_eq!(code, 200);
    let st_all_j = parse_json(&st_all).unwrap();
    let st_all_o = st_all_j.as_object().unwrap();
    let gg_all = st_all_o.get("globalGain").and_then(JsonValue::as_object).unwrap();
    assert_eq!(gg_all.get("totalOperations").and_then(JsonValue::as_u64), Some(3));
    // Slim payload contract: globalGain.projects is [] while top-level projects is preserved
    assert_eq!(
        gg_all.get("projects").and_then(JsonValue::as_array).map(<[JsonValue]>::len),
        Some(0),
        "globalGain.projects should be slimmed to [] to eliminate duplicated payload bloat"
    );
    let top_projects = st_all_o.get("projects").and_then(JsonValue::as_array).unwrap();
    assert_eq!(top_projects.len(), 1, "top-level projects must remain intact");

    let (code, _, st_62) = srv.request("GET", "/api/stats?version=0.9.62", &[], "");
    assert_eq!(code, 200);
    let st_62_j = parse_json(&st_62).unwrap();
    let st_62_o = st_62_j.as_object().unwrap();
    assert_eq!(
        st_62_o
            .get("globalGain")
            .and_then(JsonValue::as_object)
            .and_then(|g| g.get("totalOperations"))
            .and_then(JsonValue::as_u64),
        Some(1)
    );
    assert_eq!(
        st_62_o
            .get("honestDistribution")
            .and_then(JsonValue::as_object)
            .and_then(|h| h.get("totalCalls"))
            .and_then(JsonValue::as_u64),
        Some(1)
    );
    assert!(st_62_o.get("availableVersions").and_then(JsonValue::as_array).is_some());

    // /api/stats?window=24h excludes 15d and 2d rows
    let (code, _, st_24h) = srv.request("GET", "/api/stats?window=24h", &[], "");
    assert_eq!(code, 200);
    let st_24h_j = parse_json(&st_24h).unwrap();
    assert_eq!(
        st_24h_j
            .as_object()
            .unwrap()
            .get("globalGain")
            .and_then(JsonValue::as_object)
            .and_then(|g| g.get("totalOperations"))
            .and_then(JsonValue::as_u64),
        Some(1)
    );

    // Negative gates: invalid since_ms / window MUST return 400
    assert_eq!(srv.request("GET", "/api/problems?since_ms=notanumber", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/problems?since_ms=-10", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/stats?since_ms=bogus", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/stats?window=99y", &[], "").0, 400);
}

#[test]
fn detail_drawer_and_brief_hide_ephemeral_by_default_and_forward_all_filters() {
    let now = now_ms();
    let mut errors = String::new();
    // 2 real mcp 0.9.61 + 1 real cli 0.9.62 + 4 ephemeral /tmp/leaked-worktree occurrences of SAME fingerprint
    for i in 0..2u64 {
        errors.push_str(&format!(
            "{{\"timestamp\":{},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/real_{i}.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.61\",\"errorMessage\":\"Hunk search block not found in src/real_{i}.rs\",\"wastedInputTokens\":200}}\n",
            now.saturating_sub(3_600_000 - i * 1000)
        ));
    }
    errors.push_str(&format!(
        "{{\"timestamp\":{},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/real_cli.rs\",\"operation\":\"splice\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Hunk search block not found in src/real_cli.rs\",\"wastedInputTokens\":180}}\n",
        now.saturating_sub(10_000)
    ));
    for i in 0..4u64 {
        errors.push_str(&format!(
            "{{\"timestamp\":{},\"projectRoot\":\"/tmp/leaked-worktree\",\"projectName\":\"leaked-worktree\",\"filePath\":\"src/leak_{i}.rs\",\"operation\":\"splice\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Hunk search block not found in src/leak_{i}.rs\",\"wastedInputTokens\":100}}\n",
            now.saturating_sub(5_000 - i * 100)
        ));
    }

    let srv = Step29Server::start(&errors, "", "");
    let (code, _, list_body) = srv.request("GET", "/api/problems", &[], "");
    assert_eq!(code, 200);
    let list_j = parse_json(&list_body).unwrap();
    let probs = list_j
        .as_object()
        .unwrap()
        .get("problems")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(probs.len(), 1);
    let p = probs[0].as_object().unwrap();
    let id = p.get("id").and_then(JsonValue::as_str).unwrap().to_string();
    assert_eq!(p.get("occurrences").and_then(JsonValue::as_u64), Some(3));

    // Default detail WITHOUT query params MUST default hide_ephemeral=true -> 3 (NOT 7) and 0 /tmp/ leaks
    let (code, _, det_default) = srv.request("GET", &format!("/api/problems/{id}"), &[], "");
    assert_eq!(code, 200);
    assert!(
        !det_default.contains("/tmp/leaked-worktree"),
        "default detail leaked ephemeral /tmp path: {det_default}"
    );
    let det_j = parse_json(&det_default).unwrap();
    let det_o = det_j.as_object().unwrap();
    assert_eq!(det_o.get("totalOccurrences").and_then(JsonValue::as_u64), Some(3));
    assert_eq!(
        det_o
            .get("summary")
            .and_then(JsonValue::as_object)
            .and_then(|s| s.get("occurrences"))
            .and_then(JsonValue::as_u64),
        Some(3)
    );

    // Default brief.md WITHOUT query params MUST leak 0 /tmp/ paths
    let (code, _, brief_default) =
        srv.request("GET", &format!("/api/problems/{id}/brief.md"), &[], "");
    assert_eq!(code, 200);
    assert!(
        !brief_default.contains("/tmp/leaked-worktree"),
        "default brief.md leaked ephemeral /tmp path:\n{brief_default}"
    );
    assert!(brief_default.contains("src/real_cli.rs"));

    // Explicit hide_ephemeral=0 returns all 7 occurrences on both detail and brief.md
    let (code, _, det_all) = srv.request(
        "GET",
        &format!("/api/problems/{id}?hide_ephemeral=0"),
        &[],
        "",
    );
    assert_eq!(code, 200);
    assert_eq!(
        parse_json(&det_all)
            .unwrap()
            .as_object()
            .unwrap()
            .get("totalOccurrences")
            .and_then(JsonValue::as_u64),
        Some(7)
    );
    let (code, _, brief_all) = srv.request(
        "GET",
        &format!("/api/problems/{id}/brief.md?hide_ephemeral=0"),
        &[],
        "",
    );
    assert_eq!(code, 200);
    assert!(brief_all.contains("/tmp/leaked-worktree"));

    // Forwarding surface + version filters on both detail and brief.md narrows to exact 1 occurrence
    let (code, _, det_scoped) = srv.request(
        "GET",
        &format!("/api/problems/{id}?hide_ephemeral=1&surface=cli&version=0.9.62"),
        &[],
        "",
    );
    assert_eq!(code, 200);
    assert_eq!(
        parse_json(&det_scoped)
            .unwrap()
            .as_object()
            .unwrap()
            .get("totalOccurrences")
            .and_then(JsonValue::as_u64),
        Some(1)
    );

    let (code, _, brief_scoped) = srv.request(
        "GET",
        &format!("/api/problems/{id}/brief.md?hide_ephemeral=1&surface=mcp&version=0.9.61"),
        &[],
        "",
    );
    assert_eq!(code, 200);
    assert!(brief_scoped.contains("src/real_0.rs"));
    assert!(!brief_scoped.contains("src/real_cli.rs"));

    // Negative gate: invalid brief.md params -> 400
    assert_eq!(
        srv.request("GET", &format!("/api/problems/{id}/brief.md?window=99y"), &[], "").0,
        400
    );
    assert_eq!(
        srv.request("GET", &format!("/api/problems/{id}?since_ms=bad"), &[], "").0,
        400
    );
}

#[test]
fn paired_project_pills_disambiguate_duplicate_basenames() {
    let now = now_ms();
    let errors = format!(
        concat!(
            "{{\"timestamp\":{t1},\"projectRoot\":\"/home/u/dev/hollow-meridian\",\"projectName\":\"hollow-meridian\",\"filePath\":\"src/a.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Hunk search block not found in a.rs\",\"wastedInputTokens\":100}}\n",
            "{{\"timestamp\":{t2},\"projectRoot\":\"/home/u/games/hollow-meridian\",\"projectName\":\"hollow-meridian\",\"filePath\":\"src/b.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Hunk search block not found in b.rs\",\"wastedInputTokens\":100}}\n",
            "{{\"timestamp\":{t3},\"projectRoot\":\"/home/u/dev/ada\",\"projectName\":\"ada\",\"filePath\":\"src/c.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Hunk search block not found in c.rs\",\"wastedInputTokens\":100}}\n"
        ),
        t1 = now.saturating_sub(30_000),
        t2 = now.saturating_sub(20_000),
        t3 = now.saturating_sub(10_000),
    );

    let srv = Step29Server::start(&errors, "", "");
    let (code, _, body) = srv.request("GET", "/api/problems", &[], "");
    assert_eq!(code, 200);
    let j = parse_json(&body).unwrap();
    let prob = j
        .as_object()
        .unwrap()
        .get("problems")
        .and_then(JsonValue::as_array)
        .unwrap()[0]
        .as_object()
        .unwrap();
    let roots: Vec<&str> = prob
        .get("projects")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    let names: Vec<&str> = prob
        .get("projectNames")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .collect();
    assert_eq!(roots.len(), 3);
    assert_eq!(roots.len(), names.len());
    for (root, name) in roots.iter().zip(names.iter()) {
        assert!(
            root.ends_with(name),
            "paired projectName '{name}' does not match root '{root}'"
        );
    }
    assert!(names.contains(&"dev/hollow-meridian"));
    assert!(names.contains(&"games/hollow-meridian"));
    assert!(names.contains(&"ada"));
}

#[test]
fn bulk_solve_before_version_csrf_and_auto_reopen_on_regression() {
    let now = now_ms();
    let errors = format!(
        concat!(
            "{{\"timestamp\":{t1},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/old1.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Hunk search block not found in old1.rs\",\"wastedInputTokens\":100}}\n",
            "{{\"timestamp\":{t2},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/old2.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.61\",\"errorMessage\":\"Path not found: src/old2.rs\",\"wastedInputTokens\":100}}\n",
            "{{\"timestamp\":{t3},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/cur.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Line-range splice (L4) rejected (pre-write syntax validation failed) cur\",\"wastedInputTokens\":100}}\n"
        ),
        t1 = now.saturating_sub(90_000),
        t2 = now.saturating_sub(60_000),
        t3 = now.saturating_sub(30_000),
    );

    let srv = Step29Server::start(&errors, "", "");

    // Method & CSRF & input validation negative gates
    let (code, head, _) = srv.request("GET", "/api/problems/bulk-solve", &[], "");
    assert_eq!(code, 405);
    assert!(head.contains("Allow: POST"));

    let (code, _, _) = srv.request(
        "POST",
        "/api/problems/bulk-solve",
        &[("Origin", "https://evil.example.com")],
        "{\"beforeVersion\":\"0.9.62\"}",
    );
    assert_eq!(code, 403, "cross-origin POST must be rejected");

    let (code, _, _) = srv.request(
        "POST",
        "/api/problems/bulk-solve",
        &[("Origin", "http://127.0.0.1:9999")],
        "{\"beforeVersion\":\"0.9.62\"}",
    );
    assert_eq!(code, 403, "cross-port loopback Origin must be rejected");

    let (code, _, _) = srv.request(
        "POST",
        "/api/problems/bulk-solve",
        &[],
        "{\"beforeVersion\":\"\"}",
    );
    assert_eq!(code, 400);

    let (code, _, _) = srv.request("POST", "/api/problems/bulk-solve", &[], "{bad");
    assert_eq!(code, 400);

    // Valid same-origin POST archives pre-0.9.62 problems only
    let origin = format!("http://{}", srv.addr);
    let (code, _, body) = srv.request(
        "POST",
        "/api/problems/bulk-solve",
        &[("Origin", origin.as_str())],
        "{\"beforeVersion\":\"0.9.62\",\"hideEphemeral\":true,\"note\":\"archive pre-0.9.62\"}",
    );
    assert_eq!(code, 200, "bulk-solve failed: {body}");
    let res_j = parse_json(&body).unwrap();
    let res_o = res_j.as_object().unwrap();
    assert_eq!(res_o.get("ok").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(res_o.get("solvedCount").and_then(JsonValue::as_u64), Some(2));
    assert_eq!(res_o.get("skippedActiveCount").and_then(JsonValue::as_u64), Some(1));
    let solved_ids: Vec<String> = res_o
        .get("solvedIds")
        .and_then(JsonValue::as_array)
        .unwrap()
        .iter()
        .filter_map(JsonValue::as_str)
        .map(str::to_string)
        .collect();
    assert_eq!(solved_ids.len(), 2);

    // Verify counts: 1 open (0.9.62), 2 solved (0.9.60 & 0.9.61)
    let (_, _, list_after) = srv.request("GET", "/api/problems", &[], "");
    let counts = parse_json(&list_after)
        .unwrap()
        .as_object()
        .unwrap()
        .get("counts")
        .and_then(JsonValue::as_object)
        .cloned()
        .unwrap();
    assert_eq!(counts.get("open").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(counts.get("solved").and_then(JsonValue::as_u64), Some(2));

    // Append a new 0.9.62 occurrence of the archived 0.9.60 problem -> auto-reopen as regressed!
    let future_ts = now + 60_000;
    let reg_line = format!(
        "{{\"timestamp\":{future_ts},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/old1.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Hunk search block not found in old1.rs\",\"wastedInputTokens\":120}}\n"
    );
    let mut err_buf = fs::read_to_string(srv.dir.join("errors.jsonl")).unwrap();
    err_buf.push_str(&reg_line);
    fs::write(srv.dir.join("errors.jsonl"), err_buf).unwrap();

    let (_, _, list_reg) = srv.request("GET", "/api/problems?regressed=1", &[], "");
    let reg_probs = parse_json(&list_reg)
        .unwrap()
        .as_object()
        .unwrap()
        .get("problems")
        .and_then(JsonValue::as_array)
        .map(<[JsonValue]>::to_vec)
        .unwrap();
    assert_eq!(
        reg_probs.len(),
        1,
        "archived problem MUST auto-reopen on new occurrence: {list_reg}"
    );
    assert_eq!(
        reg_probs[0].as_object().unwrap().get("status").and_then(JsonValue::as_str),
        Some("open")
    );
    assert_eq!(
        reg_probs[0].as_object().unwrap().get("regressed").and_then(JsonValue::as_bool),
        Some(true)
    );
}

#[test]
fn shared_telemetry_cache_concurrent_reads_and_client_mcp_error_and_ui_contract() {
    let now = now_ms();
    // 10 strong read gains + 1 successful splice + 1 failed splice -> net_e2e > 0, cw_net > 0, splice err 50% > 5% => NET-POSITIVE (HIGH SPLICE ERR)
    let mut gains = String::new();
    for i in 0..10u64 {
        gains.push_str(&format!(
            "{{\"t\":{},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/f{i}.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":40000,\"ac\":1200,\"n1\":10000,\"a1\":300,\"n2\":10000,\"a2\":300,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"g{i}\"}}\n",
            now.saturating_sub(120_000 - i * 1000)
        ));
    }
    gains.push_str(&format!(
        "{{\"t\":{},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/f0.rs\",\"l\":\"rust\",\"o\":\"splice\",\"nc\":4000,\"ac\":400,\"n1\":1000,\"a1\":100,\"n2\":1000,\"a2\":100,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"sp1\"}}\n",
        now.saturating_sub(50_000)
    ));
    let errors = format!(
        "{{\"timestamp\":{},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/f0.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Hunk search block not found\",\"wastedInputTokens\":100}}\n",
        now.saturating_sub(40_000)
    );

    let srv = Step29Server::start(&errors, &gains, "");

    // Seed an authentic Antigravity transcript containing a client-side MCP disabled-tool error
    let tr_dir = srv
        .dir
        .join("transcripts")
        .join("mcp-err-sess")
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&tr_dir).unwrap();
    let tr_content = concat!(
        r#"{"step_index":0,"type":"SYSTEM_MESSAGE","created_at":"2026-12-21T14:56:00Z","content":"Active Workspaces:\n- /repo/alpha"}"#, "\n",
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-12-21T14:56:01Z","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"\"aice\"","ToolName":"\"aice_read\"","Arguments":"{\"path\":\"/repo/alpha/src/f0.rs\"}"}}]}"#, "\n",
        r#"{"step_index":2,"type":"GENERIC","status":"ERROR","error":"tool aice_read is not enabled for server aice","created_at":"2026-12-21T14:56:02Z","content":"Encountered error: tool aice_read is not enabled for server aice"}"#, "\n"
    );
    fs::write(tr_dir.join("transcript.jsonl"), tr_content).unwrap();

    // Verify client_mcp_error appears and historyCoverage exposes totalRealTranscriptsFound
    let (code, _, prob_body) = srv.request("GET", "/api/problems", &[], "");
    assert_eq!(code, 200);
    let pj = parse_json(&prob_body).unwrap();
    let po = pj.as_object().unwrap();
    let hc = po.get("historyCoverage").and_then(JsonValue::as_object).unwrap();
    assert!(
        hc.get("totalRealTranscriptsFound").and_then(JsonValue::as_u64).unwrap_or(0) >= 1,
        "historyCoverage must expose totalRealTranscriptsFound: {prob_body}"
    );
    let probs = po.get("problems").and_then(JsonValue::as_array).unwrap();
    assert!(
        probs
            .iter()
            .any(|p| p.as_object().and_then(|o| o.get("category")).and_then(JsonValue::as_str) == Some("client_mcp_error")),
        "expected client_mcp_error problem in /api/problems: {prob_body}"
    );

    // Verify NET-POSITIVE (HIGH SPLICE ERR) verdict in /api/stats
    let (code, _, st_body) = srv.request("GET", "/api/stats", &[], "");
    assert_eq!(code, 200);
    let sj = parse_json(&st_body).unwrap();
    let verdict = sj
        .as_object()
        .unwrap()
        .get("globalGain")
        .and_then(JsonValue::as_object)
        .and_then(|g| g.get("endToEndVerdict"))
        .and_then(JsonValue::as_str);
    assert_eq!(verdict, Some("NET-POSITIVE (HIGH SPLICE ERR)"));

    // 16 concurrent readers against SharedTelemetryCache all return 200
    let addr = srv.addr.clone();
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let addr = addr.clone();
            let path = match i % 3 {
                0 => "/api/problems?version=0.9.62",
                1 => "/api/stats?version=0.9.62",
                _ => "/api/projects",
            };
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
    for h in handles {
        h.join().unwrap();
    }

    // Static Web UI contracts for Step 29 fixes
    let (_, _, html) = srv.request("GET", "/", &[], "");
    let (_, _, js) = srv.request("GET", "/app.js", &[], "");
    let (_, _, css) = srv.request("GET", "/styles.css", &[], "");
    for needle in [
        "id=\"filter-version\"",
        "id=\"stats-filter-version\"",
        "id=\"stats-filter-window\"",
        "id=\"btn-bulk-solve\"",
        "id=\"bulk-solve-modal\"",
        "client_mcp_error",
    ] {
        assert!(html.contains(needle), "index.html missing {needle}");
    }
    for needle in [
        "client_mcp_error",
        "totalRealTranscriptsFound",
        "availableVersions",
        "/api/problems/bulk-solve",
        "NET-POSITIVE (HIGH SPLICE ERR)",
    ] {
        assert!(js.contains(needle), "app.js missing {needle}");
    }
    assert!(!js.contains("innerHTML"), "app.js must contain 0 innerHTML");
    assert!(!js.contains(".style."), "app.js must contain 0 .style. mutations");
    for (name, content) in [("index.html", &html), ("app.js", &js), ("styles.css", &css)] {
        assert!(
            !content.contains("http://") && !content.contains("https://"),
            "{name} must contain zero external URLs"
        );
    }
}
