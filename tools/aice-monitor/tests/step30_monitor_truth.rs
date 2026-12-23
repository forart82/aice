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

struct Step30Server {
    addr: String,
    sock_addr: SocketAddr,
    dir: PathBuf,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Step30Server {
    fn start(errors: &str, gains: &str, routing: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "aice_monitor_s30_{}_{}",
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
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut buf = Vec::new();
        let _ = stream.read_to_end(&mut buf);
        let split = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap_or(buf.len());
        let head = String::from_utf8_lossy(&buf[..split]).into_owned();
        let resp_body = if split + 4 <= buf.len() {
            buf[split + 4..].to_vec()
        } else {
            Vec::new()
        };
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head, resp_body)
    }

    fn request(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let (code, head, bytes) = self.request_bytes(method, target, headers, body);
        (code, head, String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl Drop for Step30Server {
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

fn json_i64(obj: &std::collections::BTreeMap<String, JsonValue>, key: &str) -> i64 {
    obj.get(key)
        .and_then(|v| v.as_i64().or_else(|| v.as_u64().map(|u| u as i64)))
        .unwrap_or_else(|| panic!("missing integer field '{key}' in {obj:?}"))
}

#[test]
fn favicon_svg_and_binary_ico_served_with_correct_headers_and_csp() {
    let srv = Step30Server::start("", "", "");

    // /favicon.svg: 200 OK, image/svg+xml; charset=utf-8, real 64x64 SVG geometry
    let (code, head, svg_body) = srv.request("GET", "/favicon.svg", &[], "");
    assert_eq!(code, 200, "expected 200 for /favicon.svg: {head}");
    assert!(
        head.contains("Content-Type: image/svg+xml; charset=utf-8"),
        "wrong Content-Type for /favicon.svg: {head}"
    );
    assert!(
        head.contains("Cache-Control: public, max-age=86400"),
        "missing cache header on /favicon.svg: {head}"
    );
    assert!(svg_body.contains("<svg"), "invalid SVG body: {svg_body}");
    assert!(svg_body.contains("#6D28D9"), "favicon.svg missing vivid violet #6D28D9 gradient start");
    assert!(svg_body.contains("#A855F7"), "favicon.svg missing vivid violet #A855F7 gradient end");
    assert!(svg_body.contains("#FFFFFF"), "favicon.svg missing crisp white #FFFFFF ECG waveform");
    assert!(svg_body.contains("#34D399"), "favicon.svg missing bright mint #34D399 status dot");
    assert!(
        svg_body.contains("<path"),
        "favicon.svg must include geometric ECG pulse waveform path"
    );
    assert!(
        !svg_body.contains("#38bdf8") && !svg_body.contains("M28.5 14"),
        "favicon.svg must not contain legacy cyan A icon"
    );

    // /favicon.ico: 200 OK, image/x-icon, valid binary ICO header + embedded 32x32 PNG
    let (code, head, ico_bytes) = srv.request_bytes("GET", "/favicon.ico", &[], "");
    assert_eq!(code, 200, "expected 200 for /favicon.ico: {head}");
    assert!(
        head.contains("Content-Type: image/x-icon"),
        "wrong Content-Type for /favicon.ico: {head}"
    );
    assert!(
        ico_bytes.len() > 100,
        "favicon.ico must be a real binary icon, got {} bytes",
        ico_bytes.len()
    );
    assert_eq!(
        &ico_bytes[0..4],
        &[0x00, 0x00, 0x01, 0x00],
        "favicon.ico must start with valid ICO header 00 00 01 00"
    );
    assert_eq!(ico_bytes[6], 32, "favicon.ico entry width must be 32px");
    assert_eq!(ico_bytes[7], 32, "favicon.ico entry height must be 32px");
    assert!(
        ico_bytes.len() >= 30 && &ico_bytes[22..30] == b"\x89PNG\r\n\x1a\n",
        "favicon.ico payload must wrap a valid PNG image"
    );

    // HEAD support & method negative gates
    let (head_svg_code, _, head_svg_body) = srv.request_bytes("HEAD", "/favicon.svg", &[], "");
    assert_eq!(head_svg_code, 200);
    assert!(head_svg_body.is_empty());

    let (head_ico_code, _, head_ico_body) = srv.request_bytes("HEAD", "/favicon.ico", &[], "");
    assert_eq!(head_ico_code, 200);
    assert!(head_ico_body.is_empty());

    let (post_svg, post_head, _) = srv.request("POST", "/favicon.svg", &[], "");
    assert_eq!(post_svg, 405);
    assert!(post_head.contains("Allow: GET, HEAD"));

    let (del_ico, del_head, _) = srv.request("DELETE", "/favicon.ico", &[], "");
    assert_eq!(del_ico, 405);
    assert!(del_head.contains("Allow: GET, HEAD"));

    // index.html links both favicons cleanly with strict CSP ('self')
    let (html_code, _, html) = srv.request("GET", "/", &[], "");
    assert_eq!(html_code, 200);
    assert!(
        html.contains(r#"<link rel="icon" type="image/svg+xml" href="/favicon.svg">"#),
        "index.html missing SVG favicon link"
    );
    assert!(
        html.contains(r#"<link rel="icon" href="/favicon.ico" sizes="32x32">"#),
        "index.html missing ICO favicon link"
    );
}

#[test]
fn filter_consistent_projects_project_detail_stats_and_category() {
    let now = now_ms();
    let old_ts = now.saturating_sub(20 * 86_400_000);
    let rec_ts = now.saturating_sub(2 * 3_600_000);

    let errors = format!(
        concat!(
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/a_old.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Hunk search block not found in src/a_old.rs\",\"wastedInputTokens\":200}}\n",
            "{{\"timestamp\":{rec},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/a_new.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Line-range splice (L12) rejected (pre-write syntax validation failed) syntax-bad\",\"wastedInputTokens\":180}}\n",
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/beta\",\"projectName\":\"beta\",\"filePath\":\"src/b_old.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Path not found: src/b_old.rs\",\"wastedInputTokens\":90}}\n",
            "{{\"timestamp\":{rec},\"projectRoot\":\"/tmp/ephem-s30\",\"projectName\":\"ephem-s30\",\"filePath\":\"src/e.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.62\",\"errorMessage\":\"Path not found: src/e.rs\",\"wastedInputTokens\":50}}\n"
        ),
        old = old_ts,
        rec = rec_ts,
    );

    let gains = format!(
        concat!(
            "{{\"t\":{old},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/a_leg.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":4000,\"ac\":400,\"n1\":1000,\"a1\":100,\"rn\":1000,\"n2\":1000,\"a2\":100,\"s\":\"mcp\",\"h\":\"g0\"}}\n",
            "{{\"t\":{rec},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/a_new.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":20000,\"ac\":1200,\"n1\":5000,\"a1\":300,\"rn\":5000,\"n2\":5000,\"a2\":300,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"g1\"}}\n",
            "{{\"t\":{old},\"r\":\"/repo/beta\",\"p\":\"beta\",\"f\":\"src/b_old.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":8000,\"ac\":800,\"n1\":2000,\"a1\":200,\"rn\":2000,\"n2\":2000,\"a2\":200,\"s\":\"cli\",\"v\":\"0.9.60\",\"h\":\"g2\"}}\n",
            "{{\"t\":{rec},\"r\":\"/tmp/ephem-s30\",\"p\":\"ephem-s30\",\"f\":\"src/e.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":4000,\"ac\":400,\"n1\":1000,\"a1\":100,\"rn\":1000,\"n2\":1000,\"a2\":100,\"s\":\"cli\",\"v\":\"0.9.62\",\"h\":\"g3\"}}\n"
        ),
        old = old_ts,
        rec = rec_ts,
    );

    let srv = Step30Server::start(&errors, &gains, "");

    // 1. /api/projects honors version + window + hide_ephemeral
    let (c, _, body) = srv.request("GET", "/api/projects?version=0.9.62&window=24h&hide_ephemeral=1", &[], "");
    assert_eq!(c, 200);
    let pj = parse_json(&body).unwrap();
    let projs = pj.as_object().unwrap().get("projects").and_then(JsonValue::as_array).unwrap();
    let roots: Vec<&str> = projs
        .iter()
        .filter_map(|p| p.as_object()?.get("projectRoot")?.as_str())
        .collect();
    assert_eq!(roots, vec!["/repo/alpha"], "v0.9.62+24h projects must only include /repo/alpha: {body}");

    // 2. /api/projects/detail honors version + window + hide_ephemeral AND every returned problem has >0 occurrences under same filter!
    let (c, _, pd_body) = srv.request(
        "GET",
        "/api/projects/detail?root=%2Frepo%2Falpha&version=0.9.62&window=24h&hide_ephemeral=1",
        &[],
        "",
    );
    assert_eq!(c, 200, "project detail failed: {pd_body}");
    let pd_j = parse_json(&pd_body).unwrap();
    let pd_o = pd_j.as_object().unwrap();
    let ov = pd_o.get("overview").and_then(JsonValue::as_object).unwrap();
    assert_eq!(ov.get("openProblems").and_then(JsonValue::as_u64), Some(1), "only 1 open problem in v0.9.62+24h: {pd_body}");
    let pd_probs = pd_o.get("problems").and_then(JsonValue::as_array).unwrap();
    assert_eq!(pd_probs.len(), 1);
    let pid = pd_probs[0].as_object().unwrap().get("id").and_then(JsonValue::as_str).unwrap();
    let (dc, _, d_body) = srv.request(
        "GET",
        &format!("/api/problems/{pid}?project=%2Frepo%2Falpha&version=0.9.62&window=24h&hide_ephemeral=1"),
        &[],
        "",
    );
    assert_eq!(dc, 200);
    let d_j = parse_json(&d_body).unwrap();
    assert_eq!(
        d_j.as_object().unwrap().get("totalOccurrences").and_then(JsonValue::as_u64),
        Some(1),
        "problem clicked from filtered Inspect Project modal MUST NOT open 0 Occurrences drawer!"
    );

    // Project detail gain reconciles additively!
    let pd_gain = pd_o.get("gain").and_then(JsonValue::as_object).expect("project detail gain");
    let rn = json_i64(pd_gain, "realisticNativeCl100k");
    let ra = json_i64(pd_gain, "realisticAiceCl100k");
    let rs = json_i64(pd_gain, "realisticSavedCl100k");
    let tax = json_i64(pd_gain, "totalSystemicTaxCl100k");
    let net = json_i64(pd_gain, "netEndToEndTokens");
    assert_eq!(rn - ra, rs, "project detail realisticNative - realisticAice == realisticSaved");
    assert_eq!(rs - tax, net, "project detail realisticSaved - tax == netEndToEndTokens");

    // 3. /api/stats honors project filter, reconciles additive equations, and exposes legacyMixWarning
    let (sc_all, _, st_all_body) = srv.request("GET", "/api/stats", &[], "");
    assert_eq!(sc_all, 200);
    let st_all_j = parse_json(&st_all_body).unwrap();
    let st_all_o = st_all_j.as_object().unwrap();
    assert!(
        st_all_o.get("legacyMixWarning").and_then(JsonValue::as_str).is_some(),
        "unfiltered stats mixing unversioned + v0.9.62 rows must emit legacyMixWarning: {st_all_body}"
    );

    let (sc_proj, _, st_proj_body) = srv.request(
        "GET",
        "/api/stats?project=%2Frepo%2Falpha&version=0.9.62&hide_ephemeral=1",
        &[],
        "",
    );
    assert_eq!(sc_proj, 200);
    let st_proj_j = parse_json(&st_proj_body).unwrap();
    let st_proj_o = st_proj_j.as_object().unwrap();
    assert!(
        st_proj_o
            .get("legacyMixWarning")
            .is_none_or(|v| matches!(v, JsonValue::Null)),
        "v0.9.62-filtered stats must have null legacyMixWarning"
    );
    let gg = st_proj_o.get("globalGain").and_then(JsonValue::as_object).unwrap();
    assert_eq!(gg.get("totalOperations").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(gg.get("projects").and_then(JsonValue::as_array).map(<[JsonValue]>::len), Some(0));
    let g_rn = json_i64(gg, "totalRealisticNativeCl100k");
    let g_ra = json_i64(gg, "totalRealisticAiceCl100k");
    let g_rs = json_i64(gg, "totalRealisticSavedCl100k");
    let g_meas = json_i64(gg, "measuredSystemicTaxCl100k");
    let g_mod = json_i64(gg, "modeledReplayTaxCl100k");
    let g_tax = json_i64(gg, "totalSystemicTaxCl100k");
    let g_net = json_i64(gg, "netEndToEndSavedCl100k");
    assert_eq!(g_rn - g_ra, g_rs, "stats additive invariant 1 failed");
    assert_eq!(g_meas + g_mod, g_tax, "stats additive invariant 2 failed");
    assert_eq!(g_rs - g_tax, g_net, "stats additive invariant 3 failed");

    // 4. Dedicated ?category=... filter works case-insensitively and independently from ?q=...
    let (cc, _, cat_body) = srv.request(
        "GET",
        "/api/problems?category=Pre-write+syntax+validation+rejection",
        &[],
        "",
    );
    assert_eq!(cc, 200);
    let cat_j = parse_json(&cat_body).unwrap();
    let cat_probs = cat_j.as_object().unwrap().get("problems").and_then(JsonValue::as_array).unwrap();
    assert_eq!(cat_probs.len(), 1, "category filter must match mixed-case category: {cat_body}");
    assert_eq!(
        cat_probs[0].as_object().unwrap().get("category").and_then(JsonValue::as_str),
        Some("Pre-write syntax validation rejection")
    );

    // Combining ?category=...&q=no-such-term returns 0 (both filters active independently)
    let (cc2, _, cat_q_body) = srv.request(
        "GET",
        "/api/problems?category=Pre-write+syntax+validation+rejection&q=no-such-term",
        &[],
        "",
    );
    assert_eq!(cc2, 200);
    assert_eq!(
        parse_json(&cat_q_body).unwrap().as_object().unwrap().get("problems").and_then(JsonValue::as_array).unwrap().len(),
        0
    );

    // Negative gates: invalid window/since_ms on /api/projects and /api/projects/detail MUST return 400
    assert_eq!(srv.request("GET", "/api/projects?window=99y", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/projects?since_ms=bad", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/projects/detail?root=%2Frepo%2Falpha&window=99y", &[], "").0, 400);
    assert_eq!(srv.request("GET", "/api/projects/detail?root=%2Frepo%2Falpha&since_ms=-5", &[], "").0, 400);
}

#[test]
fn scoped_bulk_solve_matches_preview_and_protects_live_unversioned_and_other_projects() {
    let cur_ver = env!("CARGO_PKG_VERSION");
    let now = now_ms();
    let old_ts = now.saturating_sub(10 * 86_400_000);
    let rollout_ts = now.saturating_sub(3_600_000);
    let live_unver_ts = now.saturating_sub(300_000);

    let errors = format!(
        concat!(
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/old_a.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Hunk search block not found in old_a.rs\",\"wastedInputTokens\":100}}\n",
            "{{\"timestamp\":{roll},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/cur_a.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"mcp-agent\",\"aiceVersion\":\"{cur}\",\"errorMessage\":\"Line-range splice (L4) rejected (pre-write syntax validation failed) cur_a\",\"wastedInputTokens\":100}}\n",
            "{{\"timestamp\":{live},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"filePath\":\"src/live_unver.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"errorMessage\":\"Unsupported language for src/live_unver.bin\",\"wastedInputTokens\":0}}\n",
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/beta\",\"projectName\":\"beta\",\"filePath\":\"src/old_b.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"cli\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Path not found: src/old_b.rs\",\"wastedInputTokens\":100}}\n"
        ),
        old = old_ts,
        roll = rollout_ts,
        live = live_unver_ts,
        cur = cur_ver,
    );
    let gains = format!(
        "{{\"t\":{roll},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/cur_a.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":4000,\"ac\":400,\"n1\":1000,\"a1\":100,\"rn\":1000,\"n2\":1000,\"a2\":100,\"s\":\"mcp\",\"v\":\"{cur}\",\"h\":\"g1\"}}\n",
        roll = rollout_ts,
        cur = cur_ver,
    );

    let srv = Step30Server::start(&errors, &gains, "");

    // /api/problems?project=/repo/alpha exposes bulkSolvePreview with EXACT eligibleCount == 1
    let (c, _, body) = srv.request("GET", "/api/problems?project=%2Frepo%2Falpha", &[], "");
    assert_eq!(c, 200);
    let j = parse_json(&body).unwrap();
    let preview = j
        .as_object()
        .unwrap()
        .get("bulkSolvePreview")
        .and_then(JsonValue::as_object)
        .expect("bulkSolvePreview must be included in /api/problems");
    assert_eq!(preview.get("eligibleCount").and_then(JsonValue::as_u64), Some(1), "preview mismatch: {body}");
    assert_eq!(preview.get("skippedActiveCount").and_then(JsonValue::as_u64), Some(2), "skippedActive mismatch: {body}");

    // Negative gates on scoped bulk-solve body
    let origin = format!("http://{}", srv.addr);
    assert_eq!(
        srv.request(
            "POST",
            "/api/problems/bulk-solve",
            &[("Origin", origin.as_str())],
            &format!("{{\"beforeVersion\":\"{cur_ver}\",\"window\":\"99y\"}}"),
        )
        .0,
        400
    );
    assert_eq!(
        srv.request(
            "POST",
            "/api/problems/bulk-solve",
            &[("Origin", origin.as_str())],
            &format!("{{\"beforeVersion\":\"{cur_ver}\",\"sinceMs\":\"bad\"}}"),
        )
        .0,
        400
    );

    // Scoped POST /api/problems/bulk-solve for /repo/alpha archives EXACTLY 1 (matching preview!)
    let (bc, _, bbody) = srv.request(
        "POST",
        "/api/problems/bulk-solve",
        &[("Origin", origin.as_str())],
        &format!("{{\"beforeVersion\":\"{cur_ver}\",\"hideEphemeral\":true,\"project\":\"/repo/alpha\",\"window\":\"all\",\"note\":\"scoped alpha archive\"}}"),
    );
    assert_eq!(bc, 200, "scoped bulk-solve failed: {bbody}");
    let bj = parse_json(&bbody).unwrap();
    let bo = bj.as_object().unwrap();
    assert_eq!(bo.get("solvedCount").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(bo.get("skippedActiveCount").and_then(JsonValue::as_u64), Some(2));

    // /repo/beta's old v0.9.60 problem MUST remain OPEN (untouched!)
    let (_, _, beta_body) = srv.request("GET", "/api/problems?project=%2Frepo%2Fbeta&status=open", &[], "");
    let beta_probs = parse_json(&beta_body)
        .unwrap()
        .as_object()
        .unwrap()
        .get("problems")
        .and_then(JsonValue::as_array)
        .map(<[JsonValue]>::to_vec)
        .unwrap();
    assert_eq!(beta_probs.len(), 1, "/repo/beta must NOT be touched by /repo/alpha scoped bulk-solve: {beta_body}");

    // /repo/alpha still has 2 open problems (v0.9.62 + post-rollout live unversioned)
    let (_, _, alpha_open) = srv.request("GET", "/api/problems?project=%2Frepo%2Falpha&status=open", &[], "");
    let alpha_probs = parse_json(&alpha_open)
        .unwrap()
        .as_object()
        .unwrap()
        .get("problems")
        .and_then(JsonValue::as_array)
        .map(<[JsonValue]>::to_vec)
        .unwrap();
    assert_eq!(alpha_probs.len(), 2, "live post-rollout unversioned + v0.9.62 problems must remain open: {alpha_open}");
}

#[test]
fn unified_outlier_skewed_verdict_routing_split_and_ui_static_truth_contract() {
    let now = now_ms();
    // 1 huge winning call (+99,000 tok) + 4 small losing calls (-30 tok each) + 1 neutral call (0 tok)
    // => net_e2e > 0, losing = 4/6 = 66.7% >= 50%, p50 < 0 => OUTLIER-SKEWED (MAJORITY LOSING)
    let gains = format!(
        concat!(
            "{{\"t\":{t0},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/big.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":400000,\"ac\":4000,\"n1\":100000,\"a1\":1000,\"rn\":100000,\"n2\":100000,\"a2\":1000,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"b1\"}}\n",
            "{{\"t\":{t1},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/s1.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":400,\"ac\":520,\"n1\":100,\"a1\":130,\"rn\":100,\"n2\":100,\"a2\":130,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"s1\"}}\n",
            "{{\"t\":{t2},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/s2.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":400,\"ac\":520,\"n1\":100,\"a1\":130,\"rn\":100,\"n2\":100,\"a2\":130,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"s2\"}}\n",
            "{{\"t\":{t3},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/s3.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":400,\"ac\":520,\"n1\":100,\"a1\":130,\"rn\":100,\"n2\":100,\"a2\":130,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"s3\"}}\n",
            "{{\"t\":{t4},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/s4.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":400,\"ac\":520,\"n1\":100,\"a1\":130,\"rn\":100,\"n2\":100,\"a2\":130,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"s4\"}}\n",
            "{{\"t\":{t5},\"r\":\"/repo/alpha\",\"p\":\"alpha\",\"f\":\"src/n1.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":400,\"ac\":400,\"n1\":100,\"a1\":100,\"rn\":100,\"n2\":100,\"a2\":100,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"n1\"}}\n"
        ),
        t0 = now.saturating_sub(60_000),
        t1 = now.saturating_sub(50_000),
        t2 = now.saturating_sub(40_000),
        t3 = now.saturating_sub(30_000),
        t4 = now.saturating_sub(20_000),
        t5 = now.saturating_sub(10_000),
    );
    let routing = format!(
        concat!(
            "{{\"timestamp\":{t1},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"agent\":\"agy\",\"tool\":\"read_file\",\"target\":\"src/s1.rs\",\"routing\":\"fallback\",\"reason\":\"disabled_project\",\"voluntary\":false,\"surface\":\"hook\",\"aiceVersion\":\"0.9.62\"}}\n",
            "{{\"timestamp\":{t2},\"projectRoot\":\"/repo/alpha\",\"projectName\":\"alpha\",\"agent\":\"agy\",\"tool\":\"read_file\",\"target\":\"src/s2.rs\",\"routing\":\"fallback\",\"reason\":\"subagent_no_aice\",\"voluntary\":false,\"surface\":\"hook\",\"aiceVersion\":\"0.9.62\"}}\n"
        ),
        t1 = now.saturating_sub(55_000),
        t2 = now.saturating_sub(45_000),
    );

    let srv = Step30Server::start("", &gains, &routing);
    let (sc, _, sbody) = srv.request("GET", "/api/stats", &[], "");
    assert_eq!(sc, 200);
    let sj = parse_json(&sbody).unwrap();
    let so = sj.as_object().unwrap();
    let gg = so.get("globalGain").and_then(JsonValue::as_object).unwrap();
    assert_eq!(
        gg.get("endToEndVerdict").and_then(JsonValue::as_str),
        Some("OUTLIER-SKEWED (MAJORITY LOSING)"),
        "expected unified OUTLIER-SKEWED verdict: {sbody}"
    );
    let hd = so.get("honestDistribution").and_then(JsonValue::as_object).unwrap();
    assert_eq!(hd.get("neutralCallsCount").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(hd.get("losingCallsCount").and_then(JsonValue::as_u64), Some(4));

    let rt = so.get("routing").and_then(JsonValue::as_object).unwrap();
    assert_eq!(rt.get("actionableFallbackOps").and_then(JsonValue::as_u64), Some(1));
    assert_eq!(rt.get("expectedBypassOps").and_then(JsonValue::as_u64), Some(1));
    assert!(
        rt.get("actionableFallbackReasons")
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("subagent_no_aice"))
            .is_some()
    );
    assert!(
        rt.get("expectedBypassReasons")
            .and_then(JsonValue::as_object)
            .and_then(|m| m.get("disabled_project"))
            .is_some()
    );

    // Static UI contracts for Step 30 honest dashboard
    let (_, _, html) = srv.request("GET", "/", &[], "");
    let (_, _, js) = srv.request("GET", "/app.js", &[], "");
    let (_, _, css) = srv.request("GET", "/styles.css", &[], "");
    for needle in [
        "id=\"stats-filter-project\"",
        "id=\"stats-legacy-mix-banner\"",
        "id=\"stats-by-command-tbody\"",
        "id=\"stats-toggle-hide-ephemeral\"",
        "id=\"drawer-empty-scope-banner\"",
    ] {
        assert!(html.contains(needle), "index.html missing Step 30 element {needle}");
    }
    for needle in [
        "OUTLIER-SKEWED (MAJORITY LOSING)",
        "totalRealisticAiceCl100k",
        "measuredSystemicTaxCl100k",
        "modeledReplayTaxCl100k",
        "neutralCallsCount",
        "byCommand",
        "legacyMixWarning",
        "actionableFallbackReasons",
        "expectedBypassReasons",
        "oldestScannedTranscriptMs",
        "bulkSolvePreview",
        "duplicate_file_read",
        "uncached_input_spike",
        "post_splice_reread_or_resplice",
        "chunked_full_file_split",
        "consecutive_read_streak",
        "truncation_pagination_chain",
    ] {
        assert!(js.contains(needle), "app.js missing Step 30 identifier {needle}");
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

#[test]
fn scoped_bulk_solve_global_guard_zero_cross_project_wipeout_and_ui_clarity() {
    let cur_ver = env!("CARGO_PKG_VERSION");
    let now = now_ms();
    let t_old = now.saturating_sub(15 * 86_400_000);
    let t_v61 = now.saturating_sub(8 * 86_400_000);
    let t_v62 = now.saturating_sub(2 * 86_400_000);
    let t_cur = now.saturating_sub(3_600_000);

    // Proof #1: Shared fingerprint (Hunk search block not found) has old v0.9.60 in /repo/ada + live cur_ver in /repo/aice
    // Proof #3: Shared historical fingerprint (Path not found) has v0.9.60 in BOTH /repo/aice & /repo/ada
    // Exclusive historical fingerprints: Unsupported language ONLY in /repo/aice, Invalid line range ONLY in /repo/ada
    let errors = format!(
        concat!(
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/ada\",\"projectName\":\"ada\",\"filePath\":\"src/o1.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"agy\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Hunk search block not found in o1.rs\",\"wastedInputTokens\":100}}\n",
            "{{\"timestamp\":{cur_t},\"projectRoot\":\"/repo/aice\",\"projectName\":\"aice\",\"filePath\":\"src/c1.rs\",\"operation\":\"splice\",\"surface\":\"mcp\",\"agent\":\"agy\",\"aiceVersion\":\"{cur}\",\"errorMessage\":\"Hunk search block not found in c1.rs\",\"wastedInputTokens\":100}}\n",
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/ada\",\"projectName\":\"ada\",\"filePath\":\"src/m1.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"agy\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Path not found: src/m1.rs\",\"wastedInputTokens\":50}}\n",
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/aice\",\"projectName\":\"aice\",\"filePath\":\"src/m2.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"agy\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Path not found: src/m2.rs\",\"wastedInputTokens\":50}}\n",
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/aice\",\"projectName\":\"aice\",\"filePath\":\"src/e.dat\",\"operation\":\"read\",\"surface\":\"cli\",\"agent\":\"agy\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Unsupported language for src/e.dat\",\"wastedInputTokens\":0}}\n",
            "{{\"timestamp\":{old},\"projectRoot\":\"/repo/ada\",\"projectName\":\"ada\",\"filePath\":\"src/r.rs\",\"operation\":\"read\",\"surface\":\"mcp\",\"agent\":\"agy\",\"aiceVersion\":\"0.9.60\",\"errorMessage\":\"Invalid line range L99-L10\",\"wastedInputTokens\":0}}\n"
        ),
        old = t_old,
        cur_t = t_cur,
        cur = cur_ver,
    );
    let gains = format!(
        concat!(
            "{{\"t\":{v61},\"r\":\"/repo/ada\",\"p\":\"ada\",\"f\":\"src/a.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":4000,\"ac\":1000,\"n1\":1000,\"a1\":250,\"rn\":1000,\"n2\":1000,\"a2\":250,\"s\":\"mcp\",\"v\":\"0.9.61\",\"h\":\"g1\"}}\n",
            "{{\"t\":{v62},\"r\":\"/repo/aice\",\"p\":\"aice\",\"f\":\"src/b.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":4000,\"ac\":1000,\"n1\":1000,\"a1\":250,\"rn\":1000,\"n2\":1000,\"a2\":250,\"s\":\"mcp\",\"v\":\"0.9.62\",\"h\":\"g2\"}}\n",
            "{{\"t\":{cur_t},\"r\":\"/repo/aice\",\"p\":\"aice\",\"f\":\"src/c.rs\",\"l\":\"rust\",\"o\":\"read\",\"nc\":4000,\"ac\":1000,\"n1\":1000,\"a1\":250,\"rn\":1000,\"n2\":1000,\"a2\":250,\"s\":\"mcp\",\"v\":\"{cur}\",\"h\":\"g3\"}}\n"
        ),
        v61 = t_v61,
        v62 = t_v62,
        cur_t = t_cur,
        cur = cur_ver,
    );

    let srv = Step30Server::start(&errors, &gains, "");
    // Proof #2: Write transcripts for /repo/ada (v0.9.61) & /repo/aice (v0.9.62) sharing cli_command_timeout_bg
    let mk_tr = |proj: &str, base_ts: u64| {
        format!(
            concat!(
                r#"{{"step_index":0,"type":"USER_INPUT","timestamp":{t0},"content":"Active Workspaces:\n- {proj}"}}"#, "\n",
                r#"{{"step_index":1,"type":"PLANNER_RESPONSE","timestamp":{t1},"tool_calls":[{{"name":"run_command","args":{{"CommandLine":"\"aice read {proj}/src/big.rs\""}}}}]}}"#, "\n",
                r#"{{"step_index":2,"type":"GENERIC","status":"RUNNING","timestamp":{t2},"content":"Tool is running as a background task\nTask Description: aice read {proj}/src/big.rs"}}"#, "\n",
                r#"{{"step_index":3,"type":"PLANNER_RESPONSE","timestamp":{t3},"tool_calls":[{{"name":"call_mcp_tool","args":{{"ServerName":"aice","ToolName":"aice_read","Arguments":"{{\"path\":\"{proj}/src/ok.rs\"}}"}}}}]}}"#, "\n"
            ),
            proj = proj,
            t0 = base_ts,
            t1 = base_ts + 1_000,
            t2 = base_ts + 2_000,
            t3 = base_ts + 3_000,
        )
    };
    fs::write(srv.dir.join("transcripts").join("ada_v61.jsonl"), mk_tr("/repo/ada", t_v61 + 5_000)).unwrap();
    fs::write(srv.dir.join("transcripts").join("aice_v62.jsonl"), mk_tr("/repo/aice", t_v62 + 5_000)).unwrap();

    let origin = format!("http://{}", srv.addr);

    // 1. Preview for project=/repo/ada: ONLY 1 exclusive problem (Invalid line range) is eligible!
    // Shared active (Hunk mismatch on cur_ver) -> skippedActiveCount == 1;
    // Shared historical (Path not found + cli_command_timeout_bg) -> skippedSharedCrossProjectCount == 2!
    let (c, _, ada_prev_body) = srv.request("GET", "/api/problems?project=%2Frepo%2Fada", &[], "");
    assert_eq!(c, 200);
    let ada_prev = parse_json(&ada_prev_body)
        .unwrap()
        .as_object()
        .unwrap()
        .get("bulkSolvePreview")
        .and_then(JsonValue::as_object)
        .cloned()
        .expect("bulkSolvePreview");
    assert_eq!(ada_prev.get("eligibleCount").and_then(JsonValue::as_u64), Some(1), "ada preview must exclude active + shared: {ada_prev_body}");
    assert_eq!(ada_prev.get("skippedActiveCount").and_then(JsonValue::as_u64), Some(1), "ada preview must globally guard active aice@cur_ver: {ada_prev_body}");
    assert_eq!(ada_prev.get("skippedSharedCrossProjectCount").and_then(JsonValue::as_u64), Some(2), "ada preview must count shared cross-project skips: {ada_prev_body}");

    // 2. Proof #2 via HTTP: POST bulk-solve before 0.9.62 on /repo/ada MUST NOT archive aice@v0.9.62 or aice@cur_ver!
    let (bc1, _, b1_body) = srv.request(
        "POST",
        "/api/problems/bulk-solve",
        &[("Origin", origin.as_str())],
        r#"{"beforeVersion":"0.9.62","hideEphemeral":true,"project":"/repo/ada","window":"all"}"#,
    );
    assert_eq!(bc1, 200, "ada bulk-solve failed: {b1_body}");
    let b1 = parse_json(&b1_body).unwrap();
    let b1o = b1.as_object().unwrap();
    assert_eq!(b1o.get("solvedCount").and_then(JsonValue::as_u64), Some(1), "only ada-exclusive problem solved: {b1_body}");
    assert_eq!(b1o.get("skippedActiveCount").and_then(JsonValue::as_u64), Some(2), "both cur_ver & 0.9.62 active in aice skipped: {b1_body}");
    assert_eq!(b1o.get("skippedSharedCrossProjectCount").and_then(JsonValue::as_u64), Some(1), "shared v0.9.60 Path not found skipped: {b1_body}");

    // Verify aice@cur_ver == 1, aice@0.9.62 == 1, aice(All) == 4 (100% untouched!)
    let count_http = |qs: &str| -> usize {
        let (_, _, b) = srv.request("GET", &format!("/api/problems?{qs}"), &[], "");
        parse_json(&b)
            .unwrap()
            .as_object()
            .unwrap()
            .get("problems")
            .and_then(JsonValue::as_array)
            .unwrap()
            .len()
    };
    assert_eq!(count_http(&format!("project=%2Frepo%2Faice&version={cur_ver}&status=open")), 1, "Proof #1: aice@cur_ver MUST remain 1!");
    assert_eq!(count_http("project=%2Frepo%2Faice&version=0.9.62&status=open"), 1, "Proof #2: aice@0.9.62 MUST remain 1!");
    assert_eq!(count_http("project=%2Frepo%2Faice&status=open"), 4, "Proof #1/#2/#3: aice(All) open MUST remain 4!");

    // 3. Proof #3 via HTTP: Preview & POST bulk-solve before cur_ver on /repo/aice MUST archive ONLY aice's 1 exclusive problem,
    // keeping /repo/ada's remaining 3 open problems 100% untouched!
    let ada_open_before = count_http("project=%2Frepo%2Fada&status=open");
    assert_eq!(ada_open_before, 3);
    let (_, _, aice_prev_body) = srv.request("GET", "/api/problems?project=%2Frepo%2Faice", &[], "");
    let aice_prev = parse_json(&aice_prev_body)
        .unwrap()
        .as_object()
        .unwrap()
        .get("bulkSolvePreview")
        .and_then(JsonValue::as_object)
        .cloned()
        .unwrap();
    let prev_n = aice_prev.get("eligibleCount").and_then(JsonValue::as_u64).unwrap();
    assert_eq!(prev_n, 1, "aice preview must match 1 exclusive problem: {aice_prev_body}");
    assert_eq!(aice_prev.get("skippedSharedCrossProjectCount").and_then(JsonValue::as_u64), Some(2));

    let (bc2, _, b2_body) = srv.request(
        "POST",
        "/api/problems/bulk-solve",
        &[("Origin", origin.as_str())],
        &format!("{{\"beforeVersion\":\"{cur_ver}\",\"hideEphemeral\":true,\"project\":\"/repo/aice\",\"window\":\"all\"}}"),
    );
    assert_eq!(bc2, 200);
    let b2 = parse_json(&b2_body).unwrap();
    let b2o = b2.as_object().unwrap();
    assert_eq!(b2o.get("solvedCount").and_then(JsonValue::as_u64), Some(prev_n), "preview N MUST equal solvedCount 1:1!");
    assert_eq!(count_http("project=%2Frepo%2Fada&status=open"), ada_open_before, "Proof #3: ada MUST NOT lose any open problem!");

    // 4. UI static contracts for cross-project modal disclosure + byCommand unmatched error note
    let (_, _, js) = srv.request("GET", "/app.js", &[], "");
    assert!(js.contains("skippedSharedCrossProjectCount"), "app.js must read skippedSharedCrossProjectCount");
    assert!(js.contains("unmatched error rows"), "app.js must explain byCommand unmatched error rows");
}
