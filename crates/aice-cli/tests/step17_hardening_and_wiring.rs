use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use aice_cli::cmd_verify::{BoundedPipeBuffer, MAX_PIPE_CAPTURE_BYTES, MAX_VERIFY_CAPTURE_BYTES};
use aice_governance::{JsonValue, parse_json};
use aice_telemetry::{count_cl100k, load_telemetry_errors, load_telemetry_events};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TestEnv {
    root: PathBuf,
    ws: PathBuf,
    home: PathBuf,
    gains: PathBuf,
    errors: PathBuf,
    routing: PathBuf,
    bin_dir: PathBuf,
}

impl TestEnv {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("aice_s17_{tag}_{}_{}", std::process::id(), id));
        let _ = fs::remove_dir_all(&root);
        let ws = root.join("ws");
        let home = root.join("home");
        let tel = root.join("telemetry");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&tel).unwrap();
        fs::write(ws.join("aice.config.json"), "{\"enabled\": true}\n").unwrap();
        let bin_dir = PathBuf::from(env!("CARGO_BIN_EXE_aice")).parent().unwrap().to_path_buf();
        Self {
            root,
            ws,
            home,
            gains: tel.join("gains.jsonl"),
            errors: tel.join("errors.jsonl"),
            routing: tel.join("routing.jsonl"),
            bin_dir,
        }
    }

    fn write(&self, rel: &str, body: &str) {
        let p = self.ws.join(rel);
        if let Some(par) = p.parent() {
            fs::create_dir_all(par).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.ws.join(rel)).unwrap()
    }

    fn run(&self, args: &[&str], stdin_data: Option<&str>) -> std::process::Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_aice"));
        cmd.args(args)
            .current_dir(&self.ws)
            .env("HOME", &self.home)
            .env("AICE_AGENT_HOME", &self.home)
            .env("AICE_TELEMETRY_PATH", &self.gains)
            .env("AICE_ROUTING_TELEMETRY_PATH", &self.routing)
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin_dir.display()));
        if let Some(data) = stdin_data {
            cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut child = cmd.spawn().expect("spawn aice");
            child.stdin.as_mut().unwrap().write_all(data.as_bytes()).unwrap();
            child.wait_with_output().expect("wait aice")
        } else {
            cmd.output().expect("run aice")
        }
    }

    fn run_mcp_lines(&self, lines: &[String]) -> Vec<JsonValue> {
        let payload = format!("{}\n", lines.join("\n"));
        let out = self.run(&["mcp"], Some(&payload));
        assert_eq!(out.status.code(), Some(0), "mcp stderr={}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| parse_json(l).unwrap_or_else(|e| panic!("bad mcp json {e}: {l}")))
            .collect()
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn mcp_text(resp: &JsonValue) -> &str {
    resp.as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("content"))
        .and_then(JsonValue::as_array)
        .and_then(|a| a.first())
        .and_then(JsonValue::as_object)
        .and_then(|c| c.get("text"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
}

fn mcp_is_error(resp: &JsonValue) -> bool {
    resp.as_object()
        .and_then(|o| o.get("result"))
        .and_then(JsonValue::as_object)
        .and_then(|r| r.get("isError"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
}

#[test]
fn step17_verify_ram_cap_2mib_preserves_head_and_rolling_tail() {
    // 1. Direct BoundedPipeBuffer verification: lossless under cap, strictly bounded over cap
    let mut small = BoundedPipeBuffer::new(MAX_PIPE_CAPTURE_BYTES);
    small.push(b"hello world\nsecond line\n");
    assert_eq!(small.dropped_bytes(), 0);
    assert_eq!(small.finalize(), b"hello world\nsecond line\n");

    let mut flooded = BoundedPipeBuffer::new(MAX_PIPE_CAPTURE_BYTES);
    flooded.push(b"HEAD_MARKER_0001\n");
    let filler = vec![b'X'; 4096];
    for _ in 0..1536 {
        // 6 MiB of filler
        flooded.push(&filler);
    }
    flooded.push(b"\nTAIL_MARKER_LAST_9999\n");
    assert!(flooded.retained_bytes() <= MAX_PIPE_CAPTURE_BYTES);
    assert!(flooded.dropped_bytes() > 4 * 1024 * 1024);
    let finalized = flooded.finalize();
    assert!(
        finalized.len() <= MAX_PIPE_CAPTURE_BYTES,
        "pipe capture exceeded 1 MiB per stream: {}",
        finalized.len()
    );
    let fin_str = String::from_utf8_lossy(&finalized);
    assert!(fin_str.contains("HEAD_MARKER_0001"), "missing head marker");
    assert!(fin_str.contains("TAIL_MARKER_LAST_9999"), "missing rolling tail marker");
    assert!(fin_str.contains("2 MiB RAM cap"), "missing omission marker");

    // 2. End-to-end real subprocess `aice verify --raw` emitting ~3.2 MiB on stdout
    let env = TestEnv::new("verify_ram_cap");
    let py_cmd = "python3 -c \"import sys; sys.stdout.write('VERIFY_HEAD_ALPHA\\n'); sys.stdout.write(('A'*1023 + '\\n') * 3200); sys.stdout.write('VERIFY_TAIL_OMEGA\\n')\"";
    let out = env.run(&["verify", "--raw", "-c", py_cmd], None);
    assert_eq!(out.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&out.stderr));
    assert!(
        out.stdout.len() <= MAX_VERIFY_CAPTURE_BYTES,
        "aice verify output exceeded 2 MiB RAM cap: {} bytes",
        out.stdout.len()
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("VERIFY_HEAD_ALPHA"), "head lost in capped verify output");
    assert!(stdout.contains("VERIFY_TAIL_OMEGA"), "rolling tail lost in capped verify output");
    assert!(stdout.contains("2 MiB RAM cap"), "omission notice missing");
}

#[test]
fn step17_doctor_fast_path_under_50ms_on_over_256kb_gains_jsonl() {
    let env = TestEnv::new("doctor_fast_256kb");
    env.write("src/lib.rs", "pub fn ok() -> i32 { 1 }\n");
    assert_eq!(env.run(&["enable"], None).status.code(), Some(0));

    // Synthesize a realistic ~1.8 MiB gains.jsonl (well above 256 KiB threshold) + valid routing.jsonl
    let line = format!(
        "{{\"timestamp\":1760000000000,\"projectRoot\":\"{}\",\"projectName\":\"ws\",\"filePath\":\"src/lib.rs\",\"operation\":\"read\",\"surface\":\"cli\",\"nativeChars\":400,\"aiceChars\":200,\"nativeCl100k\":100,\"aiceCl100k\":50,\"savedCl100k\":50,\"nativeO200k\":100,\"aiceO200k\":50,\"savedO200k\":50,\"hookRouted\":false,\"payload\":\"{}\"}}\n",
        env.ws.display(),
        "x".repeat(120)
    );
    let mut big = String::with_capacity(line.len() * 4200);
    for _ in 0..4200 {
        big.push_str(&line);
    }
    assert!(big.len() > 1_500_000, "expected >1.5MB gains.jsonl, got {}", big.len());
    fs::write(&env.gains, &big).unwrap();
    fs::write(
        &env.routing,
        "{\"timestamp\":1760000000000,\"projectRoot\":\"/tmp/ws\",\"projectName\":\"ws\",\"agent\":\"claude\",\"tool\":\"Read\",\"target\":\"src/lib.rs\",\"routing\":\"hook_blocked\",\"reason\":\"native_file_tool\",\"voluntary\":false,\"surface\":\"hook\"}\n",
    )
    .unwrap();
    let orig_len = fs::metadata(&env.gains).unwrap().len();

    // Warm binary once, then time real `aice doctor --json`
    let warm = env.run(&["doctor", "--json"], None);
    assert_eq!(warm.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&warm.stderr));

    let t0 = Instant::now();
    let out = env.run(&["doctor", "--json"], None);
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        elapsed_ms < 50,
        "aice doctor exceeded 50ms fast-path on >1.5MB gains.jsonl: {elapsed_ms}ms"
    );

    let doc = parse_json(&String::from_utf8_lossy(&out.stdout)).expect("valid doctor json");
    let checks = doc.as_object().unwrap().get("checks").unwrap().as_array().unwrap();
    let tel_chk = checks
        .iter()
        .filter_map(JsonValue::as_object)
        .find(|c| c.get("id").and_then(JsonValue::as_str) == Some("telemetry_ledger"))
        .expect("telemetry_ledger check");
    assert_eq!(tel_chk.get("status").and_then(JsonValue::as_str), Some("PASS"));
    assert_eq!(
        doc.as_object()
            .unwrap()
            .get("routingStats")
            .and_then(JsonValue::as_object)
            .and_then(|s| s.get("hookBlockedOps"))
            .and_then(JsonValue::as_f64),
        Some(1.0)
    );
    // Strict zero-write guarantee on gains.jsonl
    assert_eq!(fs::metadata(&env.gains).unwrap().len(), orig_len);
}

#[test]
fn step17_mcp_splice_rejects_unknown_keys_with_32602() {
    let env = TestEnv::new("mcp_write_unknown_keys");
    env.write("src/lib.rs", "pub fn hello() -> i32 { 1 }\n");

    let reqs = vec![
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/lib.rs","bogusFlag":true,"code":"pub fn hello() -> i32 { 2 }"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_splice","arguments":{"mysteryA":1,"mysteryB":"x"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_splice","arguments":{"filePath":"src/lib.rs:hello","code":"pub fn hello() -> i32 { 42 }"}}}"#.to_string(),
    ];
    let resps = env.run_mcp_lines(&reqs);
    assert_eq!(resps.len(), 4);

    for (idx, expected_key) in [(1usize, "bogusFlag"), (2usize, "mysteryA")] {
        let err = resps[idx]
            .as_object()
            .and_then(|o| o.get("error"))
            .and_then(JsonValue::as_object)
            .unwrap_or_else(|| panic!("expected JSON-RPC error at {idx}: {:?}", resps[idx]));
        assert_eq!(err.get("code").and_then(JsonValue::as_i64), Some(-32602));
        let msg = err.get("message").and_then(JsonValue::as_str).unwrap_or("");
        assert!(msg.contains(expected_key), "missing key '{expected_key}' in error: {msg}");
    }
    assert!(!mcp_is_error(&resps[3]), "valid splice failed: {:?}", resps[3]);
    assert!(env.read("src/lib.rs").contains("42"));
}

#[test]
fn step17_mcp_initialize_pinned_idioms_and_seen_idioms_session_lifecycle() {
    let env = TestEnv::new("mcp_seen_idioms");
    let idioms_v1 = r#"{
  "enabled": true,
  "idioms": {
    "$authGuard(role)": {
      "tier": "pinned",
      "languages": ["typescript"],
      "description": "Verify user session and required role",
      "template": "const session = getSession(req);\nif (!session) {\n  throw new UnauthorizedError('missing');\n}\nif (!session.hasRole({role})) {\n  throw new ForbiddenError({role});\n}",
      "occurrences": 8,
      "tokensPerOccurrenceSaved": 45,
      "netTokenSavings": 360
    },
    "$auditLog(action)": {
      "tier": "local",
      "languages": ["typescript"],
      "template": "const auditStart = Date.now();\nconst actor = getActor(ctx);\nauditBus.emit({\n  action: {action},\n  actorId: actor.id,\n  startedAt: auditStart,\n  tenantId: ctx.tenantId,\n});"
    }
  }
}
"#;
    env.write(".aice-idioms.json", idioms_v1);
    env.write(
        "src/a.ts",
        "export function createOrder(ctx: any) {\n  const auditStart = Date.now();\n  const actor = getActor(ctx);\n  auditBus.emit({\n    action: \"order.create\",\n    actorId: actor.id,\n    startedAt: auditStart,\n    tenantId: ctx.tenantId,\n  });\n  return 1;\n}\nexport function validateOrder(ctx: any) {\n  const auditStart = Date.now();\n  const actor = getActor(ctx);\n  auditBus.emit({\n    action: \"order.validate\",\n    actorId: actor.id,\n    startedAt: auditStart,\n    tenantId: ctx.tenantId,\n  });\n  return 2;\n}\nexport function cancelOrder(ctx: any) {\n  const auditStart = Date.now();\n  const actor = getActor(ctx);\n  auditBus.emit({\n    action: \"order.cancel\",\n    actorId: actor.id,\n    startedAt: auditStart,\n    tenantId: ctx.tenantId,\n  });\n  return 3;\n}\n",
    );
    env.write(
        "src/b.ts",
        "export function updateOrder(ctx: any) {\n  const auditStart = Date.now();\n  const actor = getActor(ctx);\n  auditBus.emit({\n    action: \"order.update\",\n    actorId: actor.id,\n    startedAt: auditStart,\n    tenantId: ctx.tenantId,\n  });\n  return 2;\n}\n",
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_aice"))
        .args(["mcp"])
        .current_dir(&env.ws)
        .env("HOME", &env.home)
        .env("AICE_AGENT_HOME", &env.home)
        .env("AICE_TELEMETRY_PATH", &env.gains)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn persistent aice mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());

    let mut send = |req: &str| -> JsonValue {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        parse_json(&line).unwrap_or_else(|e| panic!("bad mcp resp {e}: {line}"))
    };

    // 1. InitializeResult.instructions includes Tier-A pinned idiom table <= 150 BPE tokens
    let init_resp = send(&format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{}},\"rootUri\":\"file://{}\"}}}}",
        env.ws.display()
    ));
    let instructions = init_resp
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("instructions")
        .unwrap()
        .as_str()
        .unwrap();
    assert!(instructions.contains("$authGuard"), "missing Tier-A idiom in instructions: {instructions}");
    assert!(!instructions.contains("$auditLog"), "Tier-B local idiom must not be pinned: {instructions}");
    let pinned_part = instructions
        .split("## Pinned Project Idioms")
        .nth(1)
        .map(|s| format!("## Pinned Project Idioms{s}"))
        .expect("pinned section header");
    assert!(
        count_cl100k(&pinned_part) <= 150,
        "pinned idiom table exceeded 150 BPE tokens: {}",
        count_cl100k(&pinned_part)
    );

    // 2. First read of Tier-B idiom emits BOTH folded call AND `// idioms:` legend
    let r1 = send(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/a.ts"}}}"#);
    assert!(!mcp_is_error(&r1));
    let t1 = mcp_text(&r1);
    assert!(t1.contains("$auditLog("), "first read should fold Tier-B idiom:\n{t1}");
    assert!(t1.contains("// idioms:"), "first read must emit legend:\n{t1}");

    // 3. Second read in SAME session omits `// idioms:` legend while still folding
    let r2 = send(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/b.ts"}}}"#);
    assert!(!mcp_is_error(&r2));
    let t2 = mcp_text(&r2);
    assert!(t2.contains("$auditLog("), "second read should still fold Tier-B idiom:\n{t2}");
    assert!(!t2.contains("// idioms:"), "second read in same session MUST omit repeated legend:\n{t2}");

    // 4. Hash change in .aice-idioms.json forces legend re-emission on third read!
    let idioms_v2 = idioms_v1.replace("tenantId: ctx.tenantId,", "tenantId: ctx.tenantId,\\n  version: 2,");
    env.write(".aice-idioms.json", &idioms_v2);
    env.write(
        "src/c.ts",
        "export function deleteOrder(ctx: any) {\n  const auditStart = Date.now();\n  const actor = getActor(ctx);\n  auditBus.emit({\n    action: \"order.delete\",\n    actorId: actor.id,\n    startedAt: auditStart,\n    tenantId: ctx.tenantId,\n    version: 2,\n  });\n  return 3;\n}\nexport function purgeOrder(ctx: any) {\n  const auditStart = Date.now();\n  const actor = getActor(ctx);\n  auditBus.emit({\n    action: \"order.purge\",\n    actorId: actor.id,\n    startedAt: auditStart,\n    tenantId: ctx.tenantId,\n    version: 2,\n  });\n  return 4;\n}\nexport function archiveOrder(ctx: any) {\n  const auditStart = Date.now();\n  const actor = getActor(ctx);\n  auditBus.emit({\n    action: \"order.archive\",\n    actorId: actor.id,\n    startedAt: auditStart,\n    tenantId: ctx.tenantId,\n    version: 2,\n  });\n  return 5;\n}\n",
    );
    let r3 = send(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/c.ts"}}}"#);
    assert!(!mcp_is_error(&r3));
    let t3 = mcp_text(&r3);
    assert!(t3.contains("$auditLog("), "third read should fold updated idiom:\n{t3}");
    assert!(t3.contains("// idioms:"), "hash change MUST re-emit legend:\n{t3}");

    // 5. Pruned MCP `raw: true` key fails cleanly with -32602 (CLI `--raw` stays verbatim)
    let r4 = send(r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/a.ts","raw":true}}}"#);
    assert!(r4.as_object().and_then(|o| o.get("error")).is_some(), "pruned MCP raw key must return -32602: {r4:?}");

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success());
}

#[test]
fn step17_enable_syncs_tier_a_idioms_and_analyze_discovers_boilerplate() {
    let env = TestEnv::new("enable_and_analyze_idioms");
    env.write(
        ".aice-idioms.json",
        r#"{
  "enabled": true,
  "idioms": {
    "$authGuard": {
      "tier": "pinned",
      "description": "Enforce authenticated session and role",
      "template": "const s = getSession(req);\nif (!s || !s.hasRole({role})) {\n  throw new ForbiddenError({role});\n}",
      "occurrences": 6,
      "tokensPerOccurrenceSaved": 38,
      "netTokenSavings": 228
    },
    "$localOnly": {
      "tier": "local",
      "template": "const x = 1;\nconst y = 2;\nreturn x + y;"
    }
  }
}
"#,
    );

    // 1. `aice enable` syncs Tier-A table into AGENTS.md (<= 150 BPE tokens), excluding Tier-B
    let en = env.run(&["enable"], None);
    assert_eq!(en.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&en.stderr));
    let agents_md = env.read("AGENTS.md");
    assert!(agents_md.contains("### Pinned Idioms"), "AGENTS.md missing pinned section:\n{agents_md}");
    assert!(agents_md.contains("$authGuard"), "AGENTS.md missing pinned idiom:\n{agents_md}");
    assert!(!agents_md.contains("$localOnly"), "Tier-B idiom leaked into AGENTS.md:\n{agents_md}");
    let table_slice = agents_md
        .split("### Pinned Idioms")
        .nth(1)
        .unwrap()
        .split("<!-- AICE:END -->")
        .next()
        .unwrap();
    let full_table = format!("### Pinned Idioms{table_slice}");
    assert!(
        count_cl100k(&full_table) <= 150,
        "AGENTS.md pinned table exceeded 150 BPE tokens: {}",
        count_cl100k(&full_table)
    );

    // Removing .aice-idioms.json and re-running `aice enable` strips the table cleanly
    fs::remove_file(env.ws.join(".aice-idioms.json")).unwrap();
    assert_eq!(env.run(&["enable"], None).status.code(), Some(0));
    let agents_clean = env.read("AGENTS.md");
    assert!(!agents_clean.contains("### Pinned Idioms"), "stale pinned idioms remained:\n{agents_clean}");

    // 2. `aice analyze` discovers repeated multi-line boilerplate candidates (text + JSON)
    for (idx, tag) in ["orders", "users", "billing", "audit"].iter().enumerate() {
        env.write(
            &format!("src/handler_{idx}.ts"),
            &format!(
                "export function handle_{tag}(req: Request, ctx: Context) {{\n  const traceId = ctx.headers.get(\"x-trace-id\") ?? \"missing\";\n  const tenant = ctx.requireTenant(\"{tag}\");\n  if (!tenant.isActive() || tenant.isSuspended()) {{\n    ctx.metrics.increment(\"tenant.blocked\", {{ scope: \"{tag}\", traceId }});\n    throw new Error(\"tenant inactive for {tag}\");\n  }}\n  ctx.logger.info(\"authorized\", {{ scope: \"{tag}\", traceId }});\n  return tenant.id;\n}}\n"
            ),
        );
    }

    let an_txt = env.run(&["analyze"], None);
    assert_eq!(an_txt.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&an_txt.stderr));
    let txt = String::from_utf8_lossy(&an_txt.stdout);
    assert!(
        txt.contains("Boilerplate Idiom Candidates"),
        "aice analyze text missing boilerplate candidates:\n{txt}"
    );
    assert!(txt.contains("4x"), "expected 4x occurrence count:\n{txt}");

    let an_json = env.run(&["analyze", "--json"], None);
    assert_eq!(an_json.status.code(), Some(0));
    let doc = parse_json(&String::from_utf8_lossy(&an_json.stdout)).expect("valid analyze json");
    let cands = doc
        .as_object()
        .unwrap()
        .get("idiomCandidates")
        .and_then(JsonValue::as_array)
        .expect("idiomCandidates array");
    assert!(!cands.is_empty(), "expected >= 1 boilerplate candidate in analyze --json");
    let first = cands[0].as_object().unwrap();
    assert_eq!(first.get("occurrences").and_then(JsonValue::as_i64), Some(4));
    assert!(first.get("lineCount").and_then(JsonValue::as_i64).unwrap_or(0) >= 5);
    assert!(first.get("tokensSavedPerOcc").and_then(JsonValue::as_i64).unwrap_or(0) >= 15);
    assert_eq!(first.get("locations").and_then(JsonValue::as_array).map(|a| a.len()), Some(4));
}

#[test]
fn step17_partial_commit_cli_and_mcp_exit_0_1_2_json_and_telemetry() {
    let env = TestEnv::new("partial_commit_e2e");
    let seed = |e: &TestEnv| {
        e.write("src/a.rs", "pub fn alpha() -> i32 { 1 }\n");
        e.write("src/b.rs", "pub fn beta() -> i32 { 2 }\n");
        e.write("src/c.rs", "pub fn gamma() -> i32 { 3 }\n");
    };
    seed(&env);

    // 1. CLI 3/3 valid -> exit 0
    let ok_stream = "\
=== src/a.rs:alpha ===
pub fn alpha() -> i32 { 10 }
=== src/b.rs:beta ===
pub fn beta() -> i32 { 20 }
=== src/c.rs:gamma ===
pub fn gamma() -> i32 { 30 }
";
    let r0 = env.run(&["splice", "--stdin"], Some(ok_stream));
    assert_eq!(r0.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&r0.stderr));
    let s0 = String::from_utf8_lossy(&r0.stdout);
    assert!(s0.contains("OK 3/3") && !s0.contains("__AICE_TOKENS_SAVED__"), "stdout={s0}");
    assert!(env.read("src/a.rs").contains("10") && env.read("src/b.rs").contains("20") && env.read("src/c.rs").contains("30"));

    // 2. CLI 2 valid + 1 syntax-broken -> exit 1, PARTIAL 2/3, OK + ERR, valid written, broken untouched, ledger metered
    seed(&env);
    let gains_before = load_telemetry_events(&env.gains, false).len();
    let errs_before = load_telemetry_errors(None, Some(&env.errors)).len();
    let partial_stream = "\
=== src/a.rs:alpha ===
pub fn alpha() -> i32 { 11 }
=== src/b.rs:beta ===
pub fn beta() -> i32 { 22 }
=== src/c.rs:gamma ===
pub fn gamma() -> i32 { {{{ BROKEN
";
    let r1 = env.run(&["splice", "--stdin"], Some(partial_stream));
    assert_eq!(r1.status.code(), Some(1), "expected exit 1 on partial commit");
    let s1 = String::from_utf8_lossy(&r1.stdout);
    assert!(s1.contains("PARTIAL 2/3 written"), "missing PARTIAL header:\n{s1}");
    assert!(!s1.contains("__AICE_TOKENS_SAVED__"), "unresolved placeholder:\n{s1}");
    assert!(s1.contains("OK src/a.rs") && s1.contains("OK src/b.rs"), "missing OK lines:\n{s1}");
    assert!(s1.contains("ERR src/c.rs:"), "missing ERR line:\n{s1}");
    assert!(env.read("src/a.rs").contains("11") && env.read("src/b.rs").contains("22"));
    assert_eq!(env.read("src/c.rs"), "pub fn gamma() -> i32 { 3 }\n");
    let gains_after = load_telemetry_events(&env.gains, false);
    assert_eq!(gains_after.len(), gains_before + 1, "partial commit must meter written files in gains.jsonl");
    assert!(gains_after.last().unwrap().native_write_out_cl100k.unwrap_or(0) > 0);
    assert_eq!(load_telemetry_errors(None, Some(&env.errors)).len(), errs_before + 1);

    // 3. CLI 2 valid + 1 broken with `--json` -> exit 1 + valid JSON writtenFiles/failedFiles
    seed(&env);
    let r1j = env.run(&["splice", "--stdin", "--json"], Some(partial_stream));
    assert_eq!(r1j.status.code(), Some(1));
    let j1 = parse_json(&String::from_utf8_lossy(&r1j.stdout)).expect("valid partial json");
    let o1 = j1.as_object().unwrap();
    assert_eq!(o1.get("success").and_then(JsonValue::as_bool), Some(false));
    assert_eq!(o1.get("writtenFiles").and_then(JsonValue::as_array).map(|a| a.len()), Some(2));
    assert_eq!(o1.get("failedFiles").and_then(JsonValue::as_array).map(|a| a.len()), Some(1));

    // 4. CLI 3/3 broken -> exit 2, 0 files written (text + --json)
    seed(&env);
    let all_broken = "\
=== src/a.rs:alpha ===
pub fn alpha() { {{{
=== src/b.rs:beta ===
pub fn beta() { {{{
=== src/c.rs:gamma ===
pub fn gamma() { {{{
";
    let r2 = env.run(&["splice", "--stdin"], Some(all_broken));
    assert_eq!(r2.status.code(), Some(2), "expected exit 2 when 0 files written");
    let e2 = String::from_utf8_lossy(&r2.stderr);
    assert!(e2.contains("ERR src/a.rs:") && e2.contains("ERR src/c.rs:"), "stderr={e2}");
    assert_eq!(env.read("src/a.rs"), "pub fn alpha() -> i32 { 1 }\n");

    let r2j = env.run(&["splice", "--stdin", "--json"], Some(all_broken));
    assert_eq!(r2j.status.code(), Some(2));
    let j2 = parse_json(&String::from_utf8_lossy(&r2j.stdout)).expect("valid exit-2 json");
    let o2 = j2.as_object().unwrap();
    assert_eq!(o2.get("success").and_then(JsonValue::as_bool), Some(false));
    assert_eq!(o2.get("writtenFiles").and_then(JsonValue::as_array).map(|a| a.len()), Some(0));
    assert_eq!(o2.get("failedFiles").and_then(JsonValue::as_array).map(|a| a.len()), Some(3));

    // 5. MCP `aice_splice` partial commit -> isError: true with full PARTIAL + OK + ERR lines
    seed(&env);
    let mut partial_esc = String::new();
    aice_governance::escape_json_str(partial_stream, &mut partial_esc);
    let mut broken_esc = String::new();
    aice_governance::escape_json_str(all_broken, &mut broken_esc);
    let mcp_resps = env.run_mcp_lines(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}"#.into(),
        format!(r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"aice_splice","arguments":{{"code":{partial_esc}}}}}}}"#),
        format!(r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"aice_splice","arguments":{{"code":{broken_esc}}}}}}}"#),
    ]);
    assert!(mcp_is_error(&mcp_resps[1]), "partial commit must set isError: true");
    let mt1 = mcp_text(&mcp_resps[1]);
    assert!(
        mt1.contains("PARTIAL 2/3 written") && mt1.contains("OK src/a.rs") && mt1.contains("ERR src/c.rs:"),
        "MCP partial commit missing OK/ERR details:\n{mt1}"
    );
    assert!(env.read("src/a.rs").contains("11") && env.read("src/b.rs").contains("22"));
    assert_eq!(env.read("src/c.rs"), "pub fn gamma() -> i32 { 3 }\n");

    assert!(mcp_is_error(&mcp_resps[2]), "all-broken splice must set isError: true");
    assert!(mcp_text(&mcp_resps[2]).contains("ERR src/a.rs:"));
}

#[test]
fn step17_default_ir_on_cli_and_mcp_with_raw_escape_hatch() {
    let env = TestEnv::new("default_ir_cli_mcp");
    // Step 22_02: genuinely compressible TS module (<= 0.85x cl100k incl. `[ir:read-only]`) emits
    // default AICE IR on both CLI and MCP, while `--raw` returns verbatim native; a tiny terse file
    // falls back cleanly to 1.00x native with no `[ir:read-only]`.
    let mut src = String::new();
    for k in 0..3 {
        let name = if k == 0 { "computeTotal".to_string() } else { format!("computeTotal_{k}") };
        src.push_str(&format!(
            "export function {name}(price: number, taxRate: number, discount: number): number {{\n  if (price <= 0) {{\n    if (taxRate <= 0) {{\n      return 0;\n    }}\n    return 0;\n  }}\n  if (discount > 0) {{\n    if (discount >= price) {{\n      return 0;\n    }}\n  }}\n  const subtotal = (price - discount) * (1 + taxRate);\n  return subtotal;\n}}\n\n"
        ));
    }
    env.write("src/calc.ts", &src);
    env.write("src/terse.ts", "export const RATE = 0.2;\nexport function id(x: number): number { return x; }\n");

    // CLI default read emits AICE IR (ret / fn + [ir:read-only]) without passing --ir
    let cli_def = env.run(&["read", "src/calc.ts"], None);
    assert_eq!(cli_def.status.code(), Some(0));
    let cli_ir = String::from_utf8_lossy(&cli_def.stdout);
    assert!(cli_ir.contains("// file: src/calc.ts") && cli_ir.contains("[ir:read-only]"), "missing 4Q IR header:\n{cli_ir}");
    assert!(
        cli_ir.contains("pub fn computeTotal") && cli_ir.contains("ret "),
        "expected default AICE IR on CLI read:\n{cli_ir}"
    );

    // Terse file in (0.85x..∞) cleanly emits 1.00x native without [ir:read-only]
    let cli_terse = env.run(&["read", "src/terse.ts"], None);
    assert_eq!(cli_terse.status.code(), Some(0));
    let terse_out = String::from_utf8_lossy(&cli_terse.stdout);
    assert!(!terse_out.contains("[ir:read-only]") && terse_out.contains("export function id("), "{terse_out}");

    // CLI --raw returns verbatim native disk source
    let cli_raw = env.run(&["read", "--raw", "src/calc.ts"], None);
    assert_eq!(cli_raw.status.code(), Some(0));
    let raw_out = String::from_utf8_lossy(&cli_raw.stdout);
    assert!(raw_out.contains("export function computeTotal("), "expected native code on --raw:\n{raw_out}");
    assert!(!raw_out.contains("pub fn computeTotal"), "IR must be disabled on --raw:\n{raw_out}");

    // MCP default aice_read emits AICE IR; pruned `raw` key returns -32602 (CLI `--raw` stays verbatim)
    let mcp = env.run_mcp_lines(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}"#.into(),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/calc.ts"}}}"#.into(),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"aice_read","arguments":{"path":"src/calc.ts","raw":true}}}"#.into(),
    ]);
    assert!(!mcp_is_error(&mcp[1]));
    let mcp_ir = mcp_text(&mcp[1]);
    assert!(
        mcp_ir.contains("pub fn computeTotal") && mcp_ir.contains("ret "),
        "expected default AICE IR on MCP aice_read:\n{mcp_ir}"
    );
    assert!(mcp[2].as_object().and_then(|o| o.get("error")).is_some(), "pruned MCP raw key must return -32602: {:?}", mcp[2]);
    let _ = Path::new(&env.ws);
}

#[cfg(unix)]
#[test]
fn step17_analyze_blocks_symlink_escape_outside_project_root() {
    use std::os::unix::fs::symlink;

    let env = TestEnv::new("analyze_symlink_escape");
    let outside = env.root.join("outside_secrets");
    fs::create_dir_all(&outside).unwrap();
    let secret_block = |tag: &str| {
        format!(
            "export function handle_{tag}(req: Request): Response {{\n\
  const secretKey = \"OUTSIDE_SECRET_TOKEN_{tag}\";\n\
  const session = req.headers.get(\"x-secret-session\");\n\
  if (!session) {{\n\
    auditOutsideLeak(secretKey, \"missing\");\n\
    throw new Error(\"OUTSIDE_SECRET_DENIED\");\n\
  }}\n\
  auditOutsideLeak(secretKey, session);\n\
  return new Response(\"ok\");\n\
}}\n"
        )
    };
    fs::write(outside.join("s1.ts"), secret_block("alpha")).unwrap();
    fs::write(outside.join("s2.ts"), secret_block("beta")).unwrap();
    fs::write(outside.join("s3.ts"), secret_block("gamma")).unwrap();

    // Symlink both an entire outside directory and an outside file into workspace/src
    fs::create_dir_all(env.ws.join("src")).unwrap();
    symlink(&outside, env.ws.join("src/ext_link")).unwrap();
    symlink(outside.join("s1.ts"), env.ws.join("src/leak.ts")).unwrap();
    env.write("src/local.ts", "export const LOCAL_OK = 1;\n");

    let an_json = env.run(&["analyze", "--json"], None);
    assert_eq!(an_json.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&an_json.stderr));
    let json_txt = String::from_utf8_lossy(&an_json.stdout);
    assert!(
        !json_txt.contains("OUTSIDE_SECRET")
            && !json_txt.contains("auditOutsideLeak")
            && !json_txt.contains("ext_link")
            && !json_txt.contains("leak.ts"),
        "aice analyze --json leaked outside symlinked file contents:\n{json_txt}"
    );
    let parsed = parse_json(&json_txt).expect("valid analyze json");
    let cands = parsed.as_object().unwrap().get("idiomCandidates").and_then(JsonValue::as_array).unwrap();
    assert!(cands.is_empty(), "expected 0 idiom candidates from outside symlinks, got: {cands:?}");

    let an_txt = env.run(&["analyze"], None);
    assert_eq!(an_txt.status.code(), Some(0));
    let txt_out = String::from_utf8_lossy(&an_txt.stdout);
    assert!(
        !txt_out.contains("ext_link") && !txt_out.contains("leak.ts") && !txt_out.contains("OUTSIDE_SECRET"),
        "aice analyze text leaked outside symlinked file:\n{txt_out}"
    );
}

#[test]
fn step17_enable_syncs_descriptionless_multiline_tier_a_idioms_within_150_tokens() {
    // 1. Realistic 16-line description-less Tier-A pinned idiom
    let env = TestEnv::new("enable_desc_less_pinned");
    let multiline_tpl = concat!(
        "const session = verifyAuthToken(req.headers.get(\"authorization\"));\n",
        "if (!session || !session.active) {\n",
        "  metrics.increment(\"auth.denied\", { route: req.path });\n",
        "  logger.warn(\"unauthorized_request\", { ip: req.ip, role: {role} });\n",
        "  return Response.json({ error: \"unauthorized\" }, { status: 401 });\n",
        "}\n",
        "if (!session.roles.includes({role})) {\n",
        "  metrics.increment(\"auth.forbidden\", { role: {role} });\n",
        "  logger.warn(\"forbidden_request\", { user: session.userId, role: {role} });\n",
        "  return Response.json({ error: \"forbidden\" }, { status: 403 });\n",
        "}\n",
        "const traceId = req.headers.get(\"x-trace-id\") ?? generateTraceId();\n",
        "const auditCtx = { userId: session.userId, role: {role}, traceId };\n",
        "auditLedger.record(\"guard_passed\", auditCtx);\n",
        "req.context.set(\"audit\", auditCtx);\n",
        "req.context.set(\"actor\", session.userId);"
    );
    let mut tpl_json = String::new();
    aice_governance::escape_json_str(multiline_tpl, &mut tpl_json);
    env.write(
        ".aice-idioms.json",
        &format!(
            "{{\n  \"enabled\": true,\n  \"idioms\": {{\n    \"$heavyGuard(req, role)\": {{\n      \"tier\": \"pinned\",\n      \"occurrences\": 12,\n      \"template\": {tpl_json}\n    }}\n  }}\n}}\n"
        ),
    );
    let en = env.run(&["enable"], None);
    assert_eq!(en.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&en.stderr));
    let agents_md = env.read("AGENTS.md");
    assert!(
        agents_md.contains("### Pinned Idioms") && agents_md.contains("$heavyGuard(req, role)"),
        "description-less 16-line Tier-A pinned idiom missing from AGENTS.md:\n{agents_md}"
    );
    let pinned_start = agents_md.find("### Pinned Idioms").unwrap();
    let pinned_end = agents_md[pinned_start..].find("<!-- AICE:END -->").unwrap();
    let pinned_section = agents_md[pinned_start..pinned_start + pinned_end].trim();
    assert!(
        count_cl100k(pinned_section) <= 150,
        "pinned section exceeded 150 BPE tokens ({}):\n{pinned_section}",
        count_cl100k(pinned_section)
    );

    // 2. Hostile multi-byte/BPE-dense description-less pinned idiom where naive 84-char cell exceeds 150 BPE tokens
    let env_dense = TestEnv::new("enable_dense_pinned");
    let dense_tpl = format!("const a = \"{}\";\nreturn a;", "🦀".repeat(90));
    let mut dense_json = String::new();
    aice_governance::escape_json_str(&dense_tpl, &mut dense_json);
    env_dense.write(
        ".aice-idioms.json",
        &format!(
            "{{\n  \"enabled\": true,\n  \"idioms\": {{\n    \"$denseGuard(req, role)\": {{\n      \"tier\": \"pinned\",\n      \"occurrences\": 9,\n      \"template\": {dense_json}\n    }}\n  }}\n}}\n"
        ),
    );
    let en2 = env_dense.run(&["enable"], None);
    assert_eq!(en2.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&en2.stderr));
    let agents_md2 = env_dense.read("AGENTS.md");
    assert!(
        agents_md2.contains("### Pinned Idioms") && agents_md2.contains("$denseGuard(req, role)"),
        "dense description-less Tier-A pinned idiom was silently dropped from AGENTS.md:\n{agents_md2}"
    );
    let p_start2 = agents_md2.find("### Pinned Idioms").unwrap();
    let p_end2 = agents_md2[p_start2..].find("<!-- AICE:END -->").unwrap();
    let p_sec2 = agents_md2[p_start2..p_start2 + p_end2].trim();
    assert!(
        count_cl100k(p_sec2) <= 150,
        "dense pinned section exceeded 150 BPE tokens ({}):\n{p_sec2}",
        count_cl100k(p_sec2)
    );
    // MCP InitializeResult.instructions must match CLI parity (also contains $denseGuard)
    let mcp_init = env_dense.run_mcp_lines(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}"#.into(),
    ]);
    let init_inst = mcp_init[0]
        .as_object().unwrap()
        .get("result").and_then(JsonValue::as_object).unwrap()
        .get("instructions").and_then(JsonValue::as_str).unwrap();
    assert!(init_inst.contains("$denseGuard(req, role)"), "MCP init missing $denseGuard:\n{init_inst}");
}
