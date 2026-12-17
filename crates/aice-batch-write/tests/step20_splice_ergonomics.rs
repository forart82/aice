use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use aice_batch_write::execute_batch_write;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempWs {
    dir: PathBuf,
}

impl TempWs {
    fn new(tag: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "aice_step20_splice_{tag}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("aice.config.json"), "{\"enabled\":true}\n").unwrap();
        Self { dir }
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).unwrap()
    }

    fn run_splice(&self, mut op: WriteOp) -> aice_batch_write::BatchWriteReport {
        if op.target_paths.is_empty()
            && let Some(ref p) = op.path
        {
            op.target_paths.push(p.clone());
        }
        let gov = authorize(PipelineRequest::new(op.clone(), self.dir.clone(), OutputSurface::Cli))
            .expect("authorize");
        execute_batch_write(gov.state(), &op).expect("execute_batch_write")
    }
}

impl Drop for TempWs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn base_op() -> WriteOp {
    WriteOp {
        path: None,
        symbol: None,
        code: None,
        from_file: None,
        from_stdin: false,
        delete: None,
        insert_after: None,
        insert_before: None,
        edits: None,
        batch: None,
        create: false,
        overwrite: false,
        force: false,
        dry_run: false,
        diff: false,
        json: false,
        preserve_docs: true,
        target_paths: vec![],
    }
}

#[test]
fn large_hunk_mismatch_pinpoints_actual_divergence_not_matching_tail() {
    // Reproduces Step 19 HO24 internal/triage/detector.go failure:
    // Search block matches L15-L28 and L45-L70 verbatim, but skips NewDetector at L30-L43.
    let ws = TempWs::new("ho24_divergence");
    let mut disk = String::from("package triage\n\nimport \"model\"\n\n");
    disk.push_str("type Config struct {\n\tCriticalCode string\n\tThreshold int\n\tBurstWindowSec int\n\tMaxBackoffMs int64\n}\n\n");
    disk.push_str("// DefaultConfig returns production triage defaults.\nfunc DefaultConfig() Config {\n\treturn Config{\n\t\tCriticalCode: \"ERR_UNKNOWN\",\n\t\tThreshold: 100,\n\t\tBurstWindowSec: 60,\n\t\tMaxBackoffMs: 15000,\n\t}\n}\n\n");
    disk.push_str("type Detector struct {\n\tcfg Config\n\tevents []model.Event\n}\n\n");
    // The omitted block on disk that caused the real HO24 mismatch!
    disk.push_str("// NewDetector builds a sliding-window burst detector.\nfunc NewDetector(cfg Config) *Detector {\n\tif cfg.Threshold <= 0 {\n\t\tcfg = DefaultConfig()\n\t}\n\treturn &Detector{cfg: cfg}\n}\n\n");
    // Long matching tail with dense tokens that used to hijack format_no_match!
    disk.push_str("func (d *Detector) Record(ev model.Event) (model.Alert, bool) {\n\tif ev.Code != d.cfg.CriticalCode {\n\t\treturn model.Alert{}, false\n\t}\n\twindowMs := int64(d.cfg.BurstWindowSec) * 1000\n\tcutoff := ev.TimestampMs - windowMs\n\t// intentional bug: strict < instead of <= drops boundary event at exact cutoff, and does not prune properly\n\tkept := d.events[:0]\n\tfor _, item := range d.events {\n\t\tif item.TimestampMs > cutoff {\n\t\t\tkept = append(kept, item)\n\t\t}\n\t}\n\tkept = append(kept, ev)\n\td.events = kept\n\treturn model.Alert{}, false\n}\n");
    ws.write("detector.go", &disk);

    let mut op = base_op();
    op.path = Some(PathBuf::from("detector.go"));
    op.code = Some(
        concat!(
            "<<<\n",
            "type Detector struct {\n\tcfg Config\n\tevents []model.Event\n}\n\n",
            "func (d *Detector) Record(ev model.Event) (model.Alert, bool) {\n",
            "\tif ev.Code != d.cfg.CriticalCode {\n\t\treturn model.Alert{}, false\n\t}\n",
            "\twindowMs := int64(d.cfg.BurstWindowSec) * 1000\n\tcutoff := ev.TimestampMs - windowMs\n",
            "\t// intentional bug: strict < instead of <= drops boundary event at exact cutoff, and does not prune properly\n",
            "\tkept := d.events[:0]\n\tfor _, item := range d.events {\n\t\tif item.TimestampMs > cutoff {\n\t\t\tkept = append(kept, item)\n\t\t}\n\t}\n",
            "\tkept = append(kept, ev)\n\td.events = kept\n\treturn model.Alert{}, false\n}\n",
            "===\n",
            "type Detector struct {\n\tcfg Config\n\tevents []model.Event\n}\n",
            ">>>\n",
        )
        .into(),
    );

    let rep = ws.run_splice(op);
    assert_eq!(rep.exit_code, 2, "mismatched hunk must fail");
    assert!(
        rep.emitted_output.contains("Hunk search block did not match target scope"),
        "out={}",
        rep.emitted_output
    );
    assert!(
        rep.emitted_output.contains("NewDetector"),
        "diagnostic MUST show the actual diverging disk region (NewDetector), not only the matching tail:\n{}",
        rep.emitted_output
    );
    assert!(
        rep.emitted_output.contains("First mismatch"),
        "diagnostic MUST pinpoint the first mismatching line:\n{}",
        rep.emitted_output
    );
}

#[test]
fn multi_hunk_mismatch_reports_hunk_index_and_ir_search_hint() {
    // Reproduces Step 19 HO17 (multi-hunk unknown index) + HO22 (AICE IR pasted into search block)
    let ws = TempWs::new("multi_hunk_ir_search");
    ws.write(
        "src/task.rs",
        concat!(
            "pub struct Lease {\n",
            "    pub acquired_at_ms: u64,\n",
            "    pub expires_at_ms: u64,\n",
            "}\n\n",
            "impl Lease {\n",
            "    pub fn is_expired(&self, now_ms: u64) -> bool {\n",
            "        now_ms > self.expires_at_ms\n",
            "    }\n",
            "}\n",
        ),
    );

    let mut op = base_op();
    op.path = Some(PathBuf::from("src/task.rs"));
    op.code = Some(
        concat!(
            "<<<\n",
            "    pub acquired_at_ms: u64,\n",
            "===\n",
            "    pub acquired_at_ms: u64,\n",
            ">>>\n",
            "<<<\n",
            "  pub fn is_expired(&self, now_ms:u64) -> bool:\n",
            "    ret now_ms > self.expires_at_ms\n",
            "===\n",
            "    pub fn is_expired(&self, now_ms: u64) -> bool {\n",
            "        now_ms >= self.expires_at_ms\n",
            "    }\n",
            ">>>\n",
        )
        .into(),
    );

    let rep = ws.run_splice(op);
    assert_eq!(rep.exit_code, 2);
    assert!(
        rep.emitted_output.contains("Hunk #2/2"),
        "must identify failing hunk index Hunk #2/2:\n{}",
        rep.emitted_output
    );
    assert!(
        rep.emitted_output.contains("AICE IR") && rep.emitted_output.contains("is_expired"),
        "must hint that search block looks like AICE IR and show native disk context:\n{}",
        rep.emitted_output
    );
}

#[test]
fn ambiguous_hunk_shows_distinguishing_after_context_and_hint() {
    // Reproduces Step 19 HO26 OrderController.php & sql/order_queries.sql where
    // the 2 lines BEFORE the match are identical across matches, and unique lines come AFTER.
    let ws = TempWs::new("ho26_ambiguous");
    ws.write(
        "sql/order_queries.sql",
        concat!(
            "-- name: find_order_summary\n",
            "SELECT\n",
            "    id,\n",
            "    net_subtotal_cents,\n",
            "    vat_cents,\n",
            "    total_amount_cents,\n",
            "    status\n",
            "FROM orders WHERE id = :id;\n\n",
            "-- name: list_recent_orders\n",
            "SELECT\n",
            "    id,\n",
            "    net_subtotal_cents,\n",
            "    vat_cents,\n",
            "    total_amount_cents,\n",
            "    created_at\n",
            "FROM orders ORDER BY created_at DESC;\n",
        ),
    );

    let mut op = base_op();
    op.path = Some(PathBuf::from("sql/order_queries.sql"));
    op.code = Some(
        "<<<\n    total_amount_cents,\n===\n    tax_inclusive_total_cents,\n>>>\n".into(),
    );

    let rep = ws.run_splice(op);
    assert_eq!(rep.exit_code, 2);
    assert!(rep.emitted_output.contains("Ambiguous hunk matched 2 locations"));
    // Both distinguishing AFTER lines ("status" and "created_at") MUST appear in preview!
    assert!(
        rep.emitted_output.contains("status") && rep.emitted_output.contains("created_at"),
        "ambiguous preview MUST include lines after match to distinguish locations:\n{}",
        rep.emitted_output
    );
    assert!(
        rep.emitted_output.contains("surrounding lines") || rep.emitted_output.contains("L"),
        "ambiguous diagnostic must include actionable disambiguation hint:\n{}",
        rep.emitted_output
    );
}

#[test]
fn malformed_hunk_reports_payload_context_not_unrelated_disk_line() {
    // Reproduces Step 19 HO21/HO26 missing closing '>>>' showing unrelated disk lines 1-6.
    let ws = TempWs::new("malformed_hunk");
    ws.write(
        "src/order.php",
        "<?php\ndeclare(strict_types=1);\n// UNRELATED_DISK_HEADER_LINE\nfunction a() { return 1; }\n",
    );

    let mut op = base_op();
    op.path = Some(PathBuf::from("src/order.php"));
    op.code = Some(
        "<<<\nfunction a() { return 1; }\n===\nfunction a() { return 2; }\n".into(),
    );

    let rep = ws.run_splice(op);
    assert_eq!(rep.exit_code, 2);
    assert!(
        rep.emitted_output.contains("Malformed hunk: missing closing '>>>' marker"),
        "out={}",
        rep.emitted_output
    );
    assert!(
        !rep.emitted_output.contains("UNRELATED_DISK_HEADER_LINE"),
        "malformed hunk must NOT dump unrelated disk line 1 context:\n{}",
        rep.emitted_output
    );
    assert!(
        rep.emitted_output.contains("<<<") && rep.emitted_output.contains(">>>"),
        "malformed hunk must include format hint:\n{}",
        rep.emitted_output
    );
}

#[test]
fn go_native_syntax_never_falsely_rejected_while_real_aice_ir_rejected_cleanly() {
    let ws = TempWs::new("go_ir_guard");
    ws.write(
        "internal/parser/stream_parser.go",
        concat!(
            "package parser\n\n",
            "type Config struct {\n",
            "\tmodule string\n",
            "}\n\n",
            "func Parse(raw string) (string, bool) {\n",
            "\tsep := `C:\\`\n",
            "\tpat := `a ::= b`\n",
            "\tret := sep + pat + raw\n",
            "\treturn ret, true\n",
            "}\n",
        ),
    );

    // 1. Legitimate native Go with `:=`, raw backtick string ending in `\`, `::=` inside next backtick,
    //    `module string` struct field, and variable named `ret` MUST SUCCEED!
    let mut good = base_op();
    good.path = Some(PathBuf::from("internal/parser/stream_parser.go"));
    good.code = Some(
        concat!(
            "<<<\n",
            "\tsep := `C:\\`\n",
            "\tpat := `a ::= b`\n",
            "\tret := sep + pat + raw\n",
            "===\n",
            "\tsep := `D:\\`\n",
            "\tpat := `x ::= y`\n",
            "\tret := sep + pat + raw\n",
            ">>>\n",
        )
        .into(),
    );
    let rep_ok = ws.run_splice(good);
    assert_eq!(
        rep_ok.exit_code, 0,
        "valid native Go MUST NOT trigger false AICE IR rejection:\n{}",
        rep_ok.emitted_output
    );

    // Also test replacing struct field `module string` directly in native Go
    let mut struct_op = base_op();
    struct_op.path = Some(PathBuf::from("internal/parser/stream_parser.go"));
    struct_op.code = Some("<<<\n\tmodule string\n===\n\tmodule string\n\tregion string\n>>>\n".into());
    let rep_struct = ws.run_splice(struct_op);
    assert_eq!(
        rep_struct.exit_code, 0,
        "valid native Go struct field 'module string' MUST NOT trigger false AICE IR rejection:\n{}",
        rep_struct.emitted_output
    );

    // 2. Real AICE IR pasted into Go splice MUST reject with crystal-clear native Go hint
    let mut bad = base_op();
    bad.path = Some(PathBuf::from("internal/parser/stream_parser.go"));
    bad.code = Some("<<<\n\treturn ret, true\n===\n\tfields ::= strings.Fields(raw)\n\tret { fields[0], true }\n>>>\n".into());
    let rep_bad = ws.run_splice(bad);
    assert_eq!(rep_bad.exit_code, 2);
    assert!(
        rep_bad.emitted_output.contains("Native-only write rejected AICE IR")
            && rep_bad.emitted_output.contains(":="),
        "Go AICE IR rejection must explain native ':=' replacement clearly:\n{}",
        rep_bad.emitted_output
    );
}

#[test]
fn plaintext_disclosure_and_sfc_force_unbypassability() {
    let ws = TempWs::new("plaintext_and_sfc");
    ws.write("notes.txt", "alpha\nbeta\n");
    ws.write(".env", "PORT=3000\n");
    ws.write("src/lib.rs", "pub fn ok() -> i32 { 1 }\n");
    let orig_vue = "<template>\n  <div>ok</div>\n</template>\n<script lang=\"ts\">\nconst n: number = 1;\n</script>\n";
    ws.write("src/App.vue", orig_vue);

    // 1. PlainText .txt commit emits explicit PlainText honesty tag
    let mut op_txt = base_op();
    op_txt.path = Some(PathBuf::from("notes.txt"));
    op_txt.code = Some("<<<\nbeta\n===\ngamma\n>>>\n".into());
    let rep_txt = ws.run_splice(op_txt);
    assert_eq!(rep_txt.exit_code, 0, "out={}", rep_txt.emitted_output);
    assert!(
        rep_txt.emitted_output.contains("[PlainText: binary/size checked; no AST grammar]"),
        "PlainText .txt commit must emit honesty disclosure:\n{}",
        rep_txt.emitted_output
    );

    // 2. PlainText .env commit emits explicit PlainText honesty tag
    let mut op_env = base_op();
    op_env.path = Some(PathBuf::from(".env"));
    op_env.code = Some("<<<\nPORT=3000\n===\nPORT=8080\n>>>\n".into());
    let rep_env = ws.run_splice(op_env);
    assert_eq!(rep_env.exit_code, 0, "out={}", rep_env.emitted_output);
    assert!(
        rep_env.emitted_output.contains("[PlainText: binary/size checked; no AST grammar]"),
        "PlainText .env commit must emit honesty disclosure:\n{}",
        rep_env.emitted_output
    );

    // 3. Binary NUL byte in PlainText .txt is STILL rejected (at governance or firewall)
    let mut op_nul = base_op();
    op_nul.path = Some(PathBuf::from("notes.txt"));
    op_nul.target_paths.push(PathBuf::from("notes.txt"));
    op_nul.code = Some("<<<\ngamma\n===\nbad\0byte\n>>>\n".into());
    match authorize(PipelineRequest::new(op_nul.clone(), ws.dir.clone(), OutputSurface::Cli)) {
        Err(aice_governance::GovernanceError::BinaryWriteForbidden(_)) => {}
        Ok(gov) => {
            let rep_nul = execute_batch_write(gov.state(), &op_nul).expect("exec");
            assert_eq!(rep_nul.exit_code, 2, "NUL byte in .txt must be rejected");
        }
        Err(other) => panic!("unexpected governance error for NUL byte: {other}"),
    }

    // 4. Valid Rust commit MUST NOT emit PlainText tag
    let mut op_rs = base_op();
    op_rs.path = Some(PathBuf::from("src/lib.rs"));
    op_rs.code = Some("<<<\npub fn ok() -> i32 { 1 }\n===\npub fn ok() -> i32 { 2 }\n>>>\n".into());
    let rep_rs = ws.run_splice(op_rs);
    assert_eq!(rep_rs.exit_code, 0);
    assert!(
        !rep_rs.emitted_output.contains("[PlainText:"),
        "Rust commit must NOT emit PlainText tag:\n{}",
        rep_rs.emitted_output
    );

    // 5. Valid SFC .vue commit MUST NOT emit PlainText tag (it IS AST-validated!)
    let mut op_vue_ok = base_op();
    op_vue_ok.path = Some(PathBuf::from("src/App.vue"));
    op_vue_ok.code = Some("<<<\nconst n: number = 1;\n===\nconst n: number = 2;\n>>>\n".into());
    let rep_vue_ok = ws.run_splice(op_vue_ok);
    assert_eq!(rep_vue_ok.exit_code, 0, "out={}", rep_vue_ok.emitted_output);
    assert!(
        !rep_vue_ok.emitted_output.contains("[PlainText:"),
        "SFC .vue commit must NOT emit PlainText tag:\n{}",
        rep_vue_ok.emitted_output
    );

    // 6. Broken SFC .vue under --force --overwrite MUST STILL be blocked and disk left byte-identical!
    let before_broken = ws.read("src/App.vue");
    let mut op_vue_bad = base_op();
    op_vue_bad.path = Some(PathBuf::from("src/App.vue"));
    op_vue_bad.force = true;
    op_vue_bad.overwrite = true;
    op_vue_bad.code = Some(
        "<template>\n  <div>ok</div>\n</template>\n<script lang=\"ts\">\nconst broken: number = (;\n</script>\n".into(),
    );
    let rep_vue_bad = ws.run_splice(op_vue_bad);
    assert_eq!(rep_vue_bad.exit_code, 2, "--force must NEVER bypass SFC SyntaxFirewall");
    assert!(
        rep_vue_bad.emitted_output.contains("ERR src/App.vue:5:"),
        "expected exact remapped ERR line 5:\n{}",
        rep_vue_bad.emitted_output
    );
    assert_eq!(ws.read("src/App.vue"), before_broken, "disk file must remain byte-identical");
}

#[test]
fn structural_hunk_firewall_rejection_preserves_exact_line_and_reason() {
    // Reproduces Step 19 HO26 r3 structural hunk rejection throwing away exact firewall line/col.
    let ws = TempWs::new("structural_fw_exact");
    ws.write(
        "src/math.rs",
        concat!(
            "pub fn a() -> i32 { 1 }\n",
            "pub fn b() -> i32 { 2 }\n",
            "pub fn c() -> i32 { 3 }\n",
            "pub fn compute(\n",
            "    alpha: i32,\n",
            "    beta: i32,\n",
            ") -> i32 {\n",
            "    alpha + beta\n",
            "}\n",
        ),
    );

    let mut op = base_op();
    op.path = Some(PathBuf::from("src/math.rs"));
    // Matches via Tier 8 structural matcher (different formatting/wrapping of `compute`),
    // while replacement introduces a syntax error on line 5!
    op.code = Some(
        "<<<\npub fn compute(alpha: i32, beta: i32) -> i32 { alpha + beta }\n===\npub fn compute(alpha: i32, beta: i32) -> i32 {\n    let broken = (alpha + ;\n    broken\n}\n>>>\n".into(),
    );

    let rep = ws.run_splice(op);
    assert_eq!(rep.exit_code, 2, "broken structural replacement must fail");
    assert!(
        rep.emitted_output.contains("ERR src/math.rs:5:"),
        "structural firewall rejection MUST preserve exact error line 5 instead of generic :1:1:\n{}",
        rep.emitted_output
    );
}
