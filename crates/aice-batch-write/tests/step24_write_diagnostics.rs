use std::fs;
use std::path::{Path, PathBuf};

use aice_batch_write::execute_batch_write;
use aice_batch_write::hunk::extract_hunk_blocks;
use aice_governance::{OutputSurface, PipelineRequest, WriteOp, authorize};

fn make_temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aice_step24_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_write(dir: &Path, rel: &str, body: &str, overwrite: bool) -> (i32, String) {
    let op = WriteOp {
        path: Some(dir.join(rel)),
        symbol: None,
        code: Some(body.to_string()),
        from_file: None,
        from_stdin: false,
        delete: None,
        insert_after: None,
        insert_before: None,
        edits: None,
        batch: None,
        create: false,
        overwrite,
        force: false,
        dry_run: false,
        diff: false,
        json: false,
        preserve_docs: true,
        target_paths: Vec::new(),
    };
    let req = PipelineRequest::new(op.clone(), dir.to_path_buf(), OutputSurface::Cli);
    let tok = authorize(req).expect("authorize failed");
    match execute_batch_write(tok.state(), &op) {
        Ok(rep) => (rep.exit_code, rep.emitted_output),
        Err(e) => (2, e),
    }
}

#[test]
fn swapped_fence_recovers_valid_edit_and_enforces_firewall() {
    let payload = "<<<\nlet x = 1;\n>>>\nlet x = 2;\n===";
    let blocks = extract_hunk_blocks(payload).expect("swapped <<< old >>> new === should recover");
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].search, "let x = 1;");
    assert_eq!(blocks[0].replace, "let x = 2;");

    let dir = make_temp_dir("swapped_fence");
    let file = dir.join("main.rs");
    fs::write(&file, "fn main() {\n    let x = 1;\n}\n").unwrap();

    // Valid swapped-fence splice succeeds
    let (rc, out) = run_write(&dir, "main.rs", payload, false);
    assert_eq!(rc, 0, "valid swapped fence failed: {out}");
    assert!(fs::read_to_string(&file).unwrap().contains("let x = 2;"));

    // Invalid syntax inside recovered replacement MUST still be rejected by SyntaxFirewall
    let bad = "<<<\nlet x = 2;\n>>>\nlet x = (;\n===";
    let (bad_rc, bad_out) = run_write(&dir, "main.rs", bad, false);
    assert_ne!(bad_rc, 0, "invalid syntax in swapped fence must fail");
    assert!(
        bad_out.contains("SyntaxFirewall"),
        "expected SyntaxFirewall rejection, got: {bad_out}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn truncated_fences_still_fail_loudly() {
    assert!(
        extract_hunk_blocks("<<<\nlet x = 1;\n>>>").is_err(),
        "truncated 2-fence <<< old >>> must fail"
    );
    assert!(
        extract_hunk_blocks("<<<\nlet x = 1;\n===\nlet x = 2;").is_err(),
        "unclosed <<< old === new must fail"
    );
}

#[test]
fn ir_pipe_prefix_emits_explicit_strip_hint_on_mismatch() {
    let dir = make_temp_dir("ir_prefix");
    let file = dir.join("views.sql");
    fs::write(
        &file,
        "CREATE VIEW v_sku_availability AS\nSELECT sku, qty FROM inventory;\n",
    )
    .unwrap();

    let payload = "<<<\nddl| CREATE VIEW v_sku_availability AS\n===\nCREATE OR REPLACE VIEW v_sku_availability AS\n>>>";
    let (rc, out) = run_write(&dir, "views.sql", payload, false);
    assert_ne!(rc, 0, "IR prefix search block must not silently match");
    assert!(
        out.contains("ddl|") && out.to_lowercase().contains("strip"),
        "expected explicit IR-prefix strip hint, got: {out}"
    );

    // Negative test: normal mismatch without IR prefix must NOT emit IR hint
    let plain_miss = "<<<\nCREATE VIEW v_nonexistent AS\n===\nCREATE VIEW v_other AS\n>>>";
    let (miss_rc, miss_out) = run_write(&dir, "views.sql", plain_miss, false);
    assert_ne!(miss_rc, 0);
    assert!(
        !miss_out.contains("read-only IR prefix"),
        "unexpected IR hint on plain mismatch: {miss_out}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn leaked_mcp_json_tail_emits_targeted_diagnostic_without_bypassing_guards() {
    // Case 1: hunk parse failure (missing closing >>> because of leaked },ServerName:)
    let err = extract_hunk_blocks("<<<\nx = 1\n===\nx = 2\n>>>},ServerName:")
        .expect_err("corrupted closing fence must fail");
    assert!(
        err.contains("transport corruption"),
        "expected leaked transport diagnostic on malformed hunk, got: {err}"
    );

    // Case 2: SyntaxFirewall failure with leaked },ServerName: in overwrite
    let dir = make_temp_dir("json_tail_fw");
    let file = dir.join("app.py");
    fs::write(&file, "x = 1\n").unwrap();
    let (rc, out) = run_write(&dir, "app.py", "x = 2\n>>>},ServerName:", true);
    assert_ne!(rc, 0, "SyntaxFirewall must still reject corrupted overwrite");
    assert!(out.contains("SyntaxFirewall"), "got: {out}");
    assert!(
        out.contains("transport corruption"),
        "expected leaked transport diagnostic on firewall failure, got: {out}"
    );

    // Negative test: ordinary syntax error must NOT emit transport diagnostic
    let (norm_rc, norm_out) = run_write(&dir, "app.py", "def broken(:\n", true);
    assert_ne!(norm_rc, 0);
    assert!(
        !norm_out.contains("transport corruption"),
        "unexpected transport diagnostic on normal syntax error: {norm_out}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ambiguous_sql_hunk_annotates_query_name_headers() {
    let dir = make_temp_dir("sql_ambig");
    let file = dir.join("order_queries.sql");
    fs::write(
        &file,
        "-- name: find_order_summary\n\
         SELECT\n\
             id,\n\
             total_amount_cents\n\
         FROM orders\n\
         WHERE id = :order_id;\n\
         \n\
         -- name: list_admin_order_totals\n\
         SELECT\n\
             id,\n\
             total_amount_cents\n\
         FROM orders\n\
         ORDER BY id DESC;\n",
    )
    .unwrap();

    let payload = "<<<\n    total_amount_cents\n===\n    total_amount_cents AS total_cents\n>>>";
    let (rc, out) = run_write(&dir, "order_queries.sql", payload, false);
    assert_ne!(rc, 0, "ambiguous SQL hunk must still be rejected");
    assert!(out.contains("Ambiguous hunk"), "got: {out}");
    assert!(
        out.contains("find_order_summary") && out.contains("list_admin_order_totals"),
        "expected SQL -- name: header labels in ambiguity output, got: {out}"
    );
    let _ = fs::remove_dir_all(&dir);
}
