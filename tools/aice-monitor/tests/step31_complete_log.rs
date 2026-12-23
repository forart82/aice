use std::collections::HashSet;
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

struct Step31Server {
    addr: String,
    sock_addr: SocketAddr,
    dir: PathBuf,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Step31Server {
    fn start(errors: &str, gains: &str, routing: &str, transcript: Option<(&str, &str)>) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "aice_monitor_s31_{}_{}",
            std::process::id(),
            nanos
        ));
        let tr_dir = dir.join("transcripts");
        fs::create_dir_all(&tr_dir).unwrap();
        fs::write(dir.join("errors.jsonl"), errors).unwrap();
        fs::write(dir.join("gains.jsonl"), gains).unwrap();
        fs::write(dir.join("routing.jsonl"), routing).unwrap();
        if let Some((name, content)) = transcript {
            fs::write(tr_dir.join(name), content).unwrap();
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let sock_addr = listener.local_addr().unwrap();
        let addr = sock_addr.to_string();
        let cfg = MonitorConfig {
            host: "127.0.0.1".to_string(),
            port: sock_addr.port(),
            allow_non_loopback: false,
            telemetry_dir: dir.clone(),
            transcripts_dir: Some(tr_dir),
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

    fn request_bytes(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, Vec<u8>) {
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
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut buf = Vec::new();
        let _ = stream.read_to_end(&mut buf);
        let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(buf.len());
        let head = String::from_utf8_lossy(&buf[..split]).into_owned();
        let resp_body = if split + 4 <= buf.len() { buf[split + 4..].to_vec() } else { Vec::new() };
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head, resp_body)
    }

    fn request(&self, method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
        let (code, head, bytes) = self.request_bytes(method, target, headers, body);
        (code, head, String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl Drop for Step31Server {
    fn drop(&mut self) {
        trigger_shutdown(&self.shutdown, self.sock_addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

fn json_u64(obj: &std::collections::BTreeMap<String, JsonValue>, key: &str) -> u64 {
    obj.get(key)
        .and_then(JsonValue::as_u64)
        .unwrap_or_else(|| panic!("missing u64 '{key}' in {obj:?}"))
}

#[test]
fn complete_log_all_streams_filters_pagination_and_ephemeral_accounting() {
    let ts = now_ms();
    let long_msg = format!("SyntaxFirewall: {}", "X".repeat(5400));
    let legacy_1k = "L".repeat(1000);
    let errors = format!(
        concat!(
            "{{\"timestamp\":{t1},\"projectRoot\":\"/home/user/dev/alpha\",\"projectName\":\"alpha\",\"operation\":\"splice\",\"filePath\":\"src/a.rs\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"aiceVersion\":\"0.9.64\",\"wastedInputTokens\":320,\"errorMessage\":\"{long}\"}}\n",
            "{{\"timestamp\":{t2},\"projectRoot\":\"/home/user/dev/alpha\",\"projectName\":\"alpha\",\"operation\":\"read\",\"filePath\":\"src/b.rs\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.63\",\"wastedInputTokens\":120,\"errorMessage\":\"{leg}\"}}\n",
            "{{\"timestamp\":{t3},\"projectRoot\":\"/home/user/dev/beta\",\"projectName\":\"beta\",\"operation\":\"rpc\",\"filePath\":\"\",\"surface\":\"mcp\",\"agent\":\"mcp\",\"aiceVersion\":\"0.9.63\",\"wastedInputTokens\":0,\"errorMessage\":\"Method not found: server/discover\"}}\n",
            "{{\"timestamp\":{t4},\"projectRoot\":\"/tmp/aice_ephemeral_probe\",\"projectName\":\"aice_ephemeral_probe\",\"operation\":\"read\",\"filePath\":\"tmp.rs\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.64\",\"wastedInputTokens\":50,\"errorMessage\":\"File not found: tmp.rs\"}}\n"
        ),
        t1 = ts - 40_000,
        t2 = ts - 30_000,
        t3 = ts - 20_000,
        t4 = ts - 10_000,
        long = long_msg,
        leg = legacy_1k
    );
    let gains = format!(
        concat!(
            "{{\"t\":{t1},\"r\":\"/home/user/dev/alpha\",\"p\":\"alpha\",\"o\":\"read\",\"f\":\"src/a.rs\",\"l\":\"rust\",\"s\":\"mcp\",\"ag\":\"antigravity\",\"v\":\"0.9.64\",\"nc\":8000,\"ac\":1200,\"n1\":2000,\"a1\":300,\"rn\":2000,\"n2\":2000,\"a2\":300,\"h\":\"h1\"}}\n",
            "{{\"t\":{t2},\"r\":\"/home/user/dev/beta\",\"p\":\"beta\",\"o\":\"read\",\"f\":\"src/tiny.rs\",\"l\":\"rust\",\"s\":\"cli\",\"ag\":\"cli\",\"v\":\"0.9.63\",\"nc\":100,\"ac\":400,\"n1\":25,\"a1\":100,\"rn\":25,\"n2\":25,\"a2\":100,\"h\":\"h2\"}}\n",
            "{{\"t\":{t3},\"r\":\"/tmp/aice_ephemeral_probe\",\"p\":\"aice_ephemeral_probe\",\"o\":\"read\",\"f\":\"x.rs\",\"l\":\"rust\",\"s\":\"cli\",\"ag\":\"cli\",\"v\":\"0.9.64\",\"nc\":400,\"ac\":100,\"n1\":100,\"a1\":25,\"rn\":100,\"n2\":100,\"a2\":25,\"h\":\"h3\"}}\n"
        ),
        t1 = ts - 35_000,
        t2 = ts - 25_000,
        t3 = ts - 5_000
    );
    let routing = format!(
        concat!(
            "{{\"timestamp\":{t1},\"projectRoot\":\"/home/user/dev/alpha\",\"projectName\":\"alpha\",\"surface\":\"hook\",\"agent\":\"claude-code\",\"aiceVersion\":\"0.9.64\",\"tool\":\"Read\",\"target\":\"src/a.rs\",\"routing\":\"hook_blocked\",\"reason\":\"use_aice_read\",\"voluntary\":false}}\n",
            "{{\"timestamp\":{t2},\"projectRoot\":\"/home/user/dev/beta\",\"projectName\":\"beta\",\"surface\":\"hook\",\"agent\":\"claude-code\",\"aiceVersion\":\"0.9.63\",\"tool\":\"Read\",\"target\":\"src/b.rs\",\"routing\":\"fallback\",\"reason\":\"disabled_project\",\"voluntary\":false}}\n",
            "{{\"timestamp\":{t3},\"projectRoot\":\"/tmp/aice_ephemeral_probe\",\"projectName\":\"aice_ephemeral_probe\",\"surface\":\"hook\",\"agent\":\"claude-code\",\"aiceVersion\":\"0.9.64\",\"tool\":\"Read\",\"target\":\"x.rs\",\"routing\":\"fallback\",\"reason\":\"other\",\"voluntary\":false}}\n"
        ),
        t1 = ts - 32_000,
        t2 = ts - 22_000,
        t3 = ts - 2_000
    );

    let srv = Step31Server::start(&errors, &gains, &routing, None);

    // Add 1 manual problem so Manual stream is also exercised
    let (mcode, _, _) = srv.request(
        "POST",
        "/api/problems",
        &[("Content-Type", "application/json")],
        r#"{"title":"Manual UI test issue","projectRoot":"/home/user/dev/alpha","category":"manual_check","operation":"read","surface":"manual","description":"Full manual detail body"}"#,
    );
    assert_eq!(mcode, 201);

    // 1. Default GET /api/logs (hide_ephemeral=1)
    let (code, head, body) = srv.request("GET", "/api/logs", &[], "");
    assert_eq!(code, 200, "GET /api/logs failed: {head}\n{body}");
    assert!(head.contains("Content-Type: application/json; charset=utf-8"));
    let parsed = parse_json(&body).unwrap();
    let root = parsed.as_object().unwrap();
    let sc = root.get("streamCounts").unwrap().as_object().unwrap();
    let ee = root.get("ephemeralExcluded").unwrap().as_object().unwrap();
    assert_eq!(json_u64(sc, "errors"), 3, "expected 3 non-ephemeral errors (incl benign): {sc:?}");
    assert_eq!(json_u64(sc, "benignErrors"), 1, "expected 1 benign error: {sc:?}");
    assert_eq!(json_u64(sc, "gains"), 2, "expected 2 non-ephemeral gains: {sc:?}");
    assert_eq!(json_u64(sc, "routing"), 2, "expected 2 non-ephemeral routing: {sc:?}");
    assert_eq!(json_u64(sc, "manual"), 1, "expected 1 manual log: {sc:?}");
    assert_eq!(
        json_u64(sc, "all"),
        json_u64(sc, "errors") + json_u64(sc, "silent") + json_u64(sc, "gains") + json_u64(sc, "routing") + json_u64(sc, "manual")
    );
    assert_eq!(json_u64(ee, "total"), 3, "expected 3 ephemeral rows excluded: {ee:?}");

    // 2. Unhiding ephemeral (hide_ephemeral=0) reveals all 3 ephemeral rows
    let (code0, _, body0) = srv.request("GET", "/api/logs?hide_ephemeral=0", &[], "");
    assert_eq!(code0, 200);
    let r0 = parse_json(&body0).unwrap();
    let o0 = r0.as_object().unwrap();
    assert_eq!(json_u64(o0.get("streamCounts").unwrap().as_object().unwrap(), "errors"), 4);
    assert_eq!(json_u64(o0.get("ephemeralExcluded").unwrap().as_object().unwrap(), "total"), 0);

    // 3. Stream=errors returns untruncated 5400+ char message and legacyTruncated=true on 1000-char row
    let (ec, _, ebody) = srv.request("GET", "/api/logs?stream=errors&hide_ephemeral=1", &[], "");
    assert_eq!(ec, 200);
    let er = parse_json(&ebody).unwrap();
    let eitems = er.as_object().unwrap().get("items").unwrap().as_array().unwrap();
    assert_eq!(eitems.len(), 3);
    assert!(eitems.iter().any(|it| {
        let obj = it.as_object().unwrap();
        obj.get("message").and_then(JsonValue::as_str) == Some(long_msg.as_str())
            && obj.get("legacyTruncated").and_then(JsonValue::as_bool) == Some(false)
    }));
    assert!(eitems.iter().any(|it| {
        let obj = it.as_object().unwrap();
        obj.get("message").and_then(JsonValue::as_str) == Some(legacy_1k.as_str())
            && obj.get("legacyTruncated").and_then(JsonValue::as_bool) == Some(true)
    }));
    assert!(eitems.iter().any(|it| {
        let obj = it.as_object().unwrap();
        obj.get("benign").and_then(JsonValue::as_bool) == Some(true)
    }));

    // 4. Pagination walk with limit=2 covers 100% of totalMatched with 0 dupes
    let total_all = json_u64(root, "totalMatched") as usize;
    let mut seen_ids = HashSet::new();
    let mut offset = 0usize;
    while offset < total_all {
        let (pc, _, pbody) = srv.request("GET", &format!("/api/logs?offset={offset}&limit=2&sort=oldest"), &[], "");
        assert_eq!(pc, 200);
        let pj = parse_json(&pbody).unwrap();
        let pitems = pj.as_object().unwrap().get("items").unwrap().as_array().unwrap();
        assert!(!pitems.is_empty());
        for it in pitems {
            let lid = it.as_object().unwrap().get("logId").unwrap().as_str().unwrap().to_string();
            assert!(seen_ids.insert(lid), "duplicate logId across pages");
        }
        offset += pitems.len();
    }
    assert_eq!(seen_ids.len(), total_all);

    // 5. Filter checks: op, status=benign, status=win, status=blocked, status=bypass, stream=manual, stream=problems
    for (qs, min_expected) in [
        ("stream=errors&status=benign", 1usize),
        ("stream=gains&status=win&op=read", 1),
        ("stream=gains&status=loss", 1),
        ("stream=routing&status=blocked", 1),
        ("stream=routing&status=bypass", 1),
        ("stream=manual&q=Manual", 1),
        ("stream=problems&project=alpha", 3),
        ("stream=silent", 0),
    ] {
        let (fc, _, fbody) = srv.request("GET", &format!("/api/logs?{qs}"), &[], "");
        assert_eq!(fc, 200, "query failed for {qs}: {fbody}");
        let fj = parse_json(&fbody).unwrap();
        let got = json_u64(fj.as_object().unwrap(), "totalMatched") as usize;
        assert!(got >= min_expected, "expected >= {min_expected} for {qs}, got {got}");
    }

    // 6. Negative gates (invalid stream, limit=0, limit clamp, bad offset, 405)
    assert_eq!(srv.request("GET", "/api/logs?stream=bogus", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/logs?limit=0", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/logs?offset=notanumber", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/logs?sort=sideways", &[], "").0, 400);
    let (clamp_c, _, clamp_body) = srv.request("GET", "/api/logs?limit=99999", &[], "");
    assert_eq!(clamp_c, 200);
    assert_eq!(json_u64(parse_json(&clamp_body).unwrap().as_object().unwrap(), "limit"), 500);
    let (m405, h405, _) = srv.request("POST", "/api/logs", &[], "{}");
    assert_eq!(m405, 405);
    assert!(h405.contains("Allow: GET, HEAD"));
}

#[test]
fn complete_log_export_ndjson_json_csv_zero_cap_and_formula_escaping() {
    let ts = now_ms();
    let mut errors = String::new();
    // 115 rows (> default page limit 100) including CSV formula injection payloads
    for i in 0..115u64 {
        let msg = if i == 0 {
            "=CMD(\\\"calc\\\")".to_string()
        } else if i == 1 {
            "+SUM(A1:A2),\\\"quoted\\\"".to_string()
        } else {
            format!("export_row_{i}")
        };
        errors.push_str(&format!(
            "{{\"timestamp\":{},\"projectRoot\":\"/home/user/dev/alpha\",\"projectName\":\"alpha\",\"operation\":\"splice\",\"filePath\":\"src/f{}.rs\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"aiceVersion\":\"0.9.64\",\"wastedInputTokens\":10,\"errorMessage\":\"{}\"}}\n",
            ts - i * 1000,
            i,
            msg
        ));
    }
    let srv = Step31Server::start(&errors, "", "", None);

    // NDJSON (zero cap -> all 115 rows)
    let (c1, h1, b1) = srv.request("GET", "/api/logs/export?stream=errors&format=ndjson", &[], "");
    assert_eq!(c1, 200, "ndjson export failed: {h1}\n{b1}");
    assert!(h1.contains("Content-Type: application/x-ndjson; charset=utf-8"));
    assert!(h1.contains("Content-Disposition: attachment; filename=\"aice-logs.ndjson\""));
    assert_eq!(b1.lines().count(), 115, "NDJSON export silently capped rows!");

    // JSON array (zero cap -> 115 objects)
    let (c2, h2, b2) = srv.request("GET", "/api/logs/export?stream=errors&format=json", &[], "");
    assert_eq!(c2, 200);
    assert!(h2.contains("Content-Type: application/json; charset=utf-8"));
    assert!(h2.contains("Content-Disposition: attachment; filename=\"aice-logs.json\""));
    let arr = parse_json(&b2).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 115);

    // CSV (zero cap + formula injection escaping =CMD() -> '=CMD())
    let (c3, h3, b3) = srv.request("GET", "/api/logs/export?stream=errors&format=csv", &[], "");
    assert_eq!(c3, 200);
    assert!(h3.contains("Content-Type: text/csv; charset=utf-8"));
    assert!(h3.contains("Content-Disposition: attachment; filename=\"aice-logs.csv\""));
    assert_eq!(b3.lines().count(), 116, "CSV should have 1 header + 115 rows");
    assert!(
        b3.contains("\"'=CMD(\"\"calc\"\")\""),
        "CSV failed to neutralize formula injection =CMD(): {b3}"
    );
    assert!(
        b3.contains("\"'+SUM(A1:A2),\"\"quoted\"\"\""),
        "CSV failed to neutralize + formula injection"
    );

    // Negative gates
    assert_eq!(srv.request("GET", "/api/logs/export?format=xml", &[], "").0, 400);
    assert_eq!(srv.request("POST", "/api/logs/export", &[], "").0, 405);
}

#[test]
fn problem_detail_occ_search_sort_pagination_and_uncapped_affected_files() {
    let ts = now_ms();
    let mut errors = String::new();
    let long_needle = format!("SyntaxFirewall: NEEDLE_OCC_99 {}", "Z".repeat(3800));
    let legacy_1k = format!("SyntaxFirewall: {}", "Q".repeat(1000 - "SyntaxFirewall: ".len()));
    assert_eq!(legacy_1k.chars().count(), 1000);

    for i in 0..65u64 {
        let msg = if i == 10 {
            long_needle.clone()
        } else if i == 20 {
            legacy_1k.clone()
        } else {
            format!("SyntaxFirewall: unmatched brace error #{i}")
        };
        let file = format!("src/mod_{}.rs", i % 35);
        errors.push_str(&format!(
            "{{\"timestamp\":{},\"projectRoot\":\"/home/user/dev/alpha\",\"projectName\":\"alpha\",\"operation\":\"splice\",\"filePath\":\"{}\",\"surface\":\"mcp\",\"agent\":\"antigravity\",\"aiceVersion\":\"0.9.64\",\"wastedInputTokens\":100,\"errorMessage\":\"{}\"}}\n",
            ts - (65 - i) * 1000,
            file,
            msg
        ));
    }
    let srv = Step31Server::start(&errors, "", "", None);

    let (lc, _, lbody) = srv.request("GET", "/api/problems?hide_ephemeral=1", &[], "");
    assert_eq!(lc, 200);
    let lj = parse_json(&lbody).unwrap();
    let pid = lj
        .as_object()
        .unwrap()
        .get("problems")
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_object()
        .unwrap()
        .get("id")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();

    // 1. All 35 affectedFiles returned (NO 25 cap!) + pagination walk of all 65 occurrences
    let mut collected = 0usize;
    let mut first_newest_ts = 0u64;
    let mut offset = 0usize;
    while offset < 65 {
        let (dc, _, dbody) = srv.request(
            "GET",
            &format!("/api/problems/{pid}?occ_offset={offset}&occ_limit=20&occ_sort=newest"),
            &[],
            "",
        );
        assert_eq!(dc, 200, "detail request failed: {dbody}");
        let dj = parse_json(&dbody).unwrap();
        let dobj = dj.as_object().unwrap();
        assert_eq!(json_u64(dobj, "totalOccurrences"), 65);
        assert_eq!(json_u64(dobj, "totalAffectedFiles"), 35);
        assert_eq!(dobj.get("affectedFiles").unwrap().as_array().unwrap().len(), 35);
        let occs = dobj.get("recentOccurrences").unwrap().as_array().unwrap();
        if offset == 0 {
            first_newest_ts = json_u64(occs[0].as_object().unwrap(), "timestampMs");
        }
        collected += occs.len();
        offset += occs.len();
    }
    assert_eq!(collected, 65);

    // 2. occ_sort=oldest returns earliest timestamp first
    let (oc, _, obody) = srv.request("GET", &format!("/api/problems/{pid}?occ_limit=5&occ_sort=oldest"), &[], "");
    assert_eq!(oc, 200);
    let oj = parse_json(&obody).unwrap();
    let first_oldest_ts = json_u64(
        oj.as_object().unwrap().get("recentOccurrences").unwrap().as_array().unwrap()[0]
            .as_object()
            .unwrap(),
        "timestampMs",
    );
    assert!(first_oldest_ts < first_newest_ts, "occ_sort=oldest did not reverse order");

    // 3. occ_q search returns full untruncated 3800+ char message
    let (qc, _, qbody) = srv.request("GET", &format!("/api/problems/{pid}?occ_q=NEEDLE_OCC_99"), &[], "");
    assert_eq!(qc, 200);
    let qj = parse_json(&qbody).unwrap();
    let qobj = qj.as_object().unwrap();
    assert_eq!(json_u64(qobj, "totalOccurrences"), 1);
    let qocc = qobj.get("recentOccurrences").unwrap().as_array().unwrap()[0].as_object().unwrap();
    assert_eq!(qocc.get("message").and_then(JsonValue::as_str), Some(long_needle.as_str()));
    assert_eq!(qocc.get("legacyTruncated").and_then(JsonValue::as_bool), Some(false));

    // 4. Legacy 1,000-char row sets legacyTruncated=true
    let (tc, _, tbody) = srv.request("GET", &format!("/api/problems/{pid}?occ_q=QQQQQQQQ"), &[], "");
    assert_eq!(tc, 200);
    let tj = parse_json(&tbody).unwrap();
    let tocc = tj.as_object().unwrap().get("recentOccurrences").unwrap().as_array().unwrap()[0]
        .as_object()
        .unwrap();
    assert_eq!(tocc.get("legacyTruncated").and_then(JsonValue::as_bool), Some(true));

    // 5. Negative gates
    assert_eq!(srv.request("GET", &format!("/api/problems/{pid}?occ_limit=0"), &[], "").0, 400);
    assert_eq!(srv.request("GET", &format!("/api/problems/{pid}?occ_sort=random"), &[], "").0, 400);
}

#[test]
fn vivid_violet_ecg_pulse_favicon_non_a_and_logs_js_static_assets() {
    let srv = Step31Server::start("", "", "", None);

    // /favicon.svg: vivid violet gradient + crisp white ECG pulse + mint dot + ZERO letter A / cyan
    let (sc, shead, svg) = srv.request("GET", "/favicon.svg", &[], "");
    assert_eq!(sc, 200);
    assert!(shead.contains("Content-Type: image/svg+xml; charset=utf-8"));
    assert!(svg.contains("<svg"), "invalid svg: {svg}");
    assert!(svg.contains("#6D28D9") || svg.contains("#6d28d9"), "missing vivid violet start stop: {svg}");
    assert!(svg.contains("#A855F7") || svg.contains("#a855f7"), "missing vivid violet end stop: {svg}");
    assert!(svg.contains("#FFFFFF") || svg.contains("#ffffff"), "missing high-contrast white ECG pulse: {svg}");
    assert!(svg.contains("#34D399") || svg.contains("#34d399"), "missing bright mint status dot: {svg}");
    assert!(svg.contains("<path"), "missing ECG pulse path: {svg}");
    assert!(!svg.contains("#38bdf8"), "old cyan #38bdf8 must be removed from favicon.svg");
    assert!(!svg.contains("M28.5 14"), "old letter A path must be removed from favicon.svg");

    // /favicon.ico: valid 32x32 PNG-wrapped ICO
    let (ic, ihead, ico) = srv.request_bytes("GET", "/favicon.ico", &[], "");
    assert_eq!(ic, 200);
    assert!(ihead.contains("Content-Type: image/x-icon"));
    assert_eq!(&ico[0..4], &[0x00, 0x00, 0x01, 0x00]);
    assert_eq!(ico[6], 32);
    assert_eq!(ico[7], 32);
    assert!(ico.len() >= 30 && &ico[22..30] == b"\x89PNG\r\n\x1a\n");

    // /logs.js: 200 OK, application/javascript; charset=utf-8, HEAD empty, POST 405
    let (lc, lhead, lbody) = srv.request("GET", "/logs.js", &[], "");
    assert_eq!(lc, 200, "GET /logs.js failed: {lhead}");
    assert!(lhead.contains("Content-Type: application/javascript; charset=utf-8"));
    assert!(lbody.contains("AiceMonitorLogs"), "logs.js should export AiceMonitorLogs");
    let (hc, _, hbody) = srv.request_bytes("HEAD", "/logs.js", &[], "");
    assert_eq!(hc, 200);
    assert!(hbody.is_empty());
    assert_eq!(srv.request("POST", "/logs.js", &[], "").0, 405);

    // index.html uses <img src="/favicon.svg"> and loads /logs.js with 0 external URLs
    let (rc, _, html) = srv.request("GET", "/", &[], "");
    assert_eq!(rc, 200);
    assert!(html.contains(r#"src="/favicon.svg""#), "index.html missing <img src=\"/favicon.svg\"> brand mark");
    assert!(html.contains(r#"<script src="/logs.js"></script>"#), "index.html missing /logs.js script tag");
    assert!(!html.to_ascii_lowercase().contains("http://") && !html.to_ascii_lowercase().contains("https://"));
}
