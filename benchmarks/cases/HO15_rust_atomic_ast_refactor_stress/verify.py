#!/usr/bin/env python3
"""Independent v2.0 quality-hardened oracle for HO15 (Rust multi-crate API migration)."""
from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_TEST_NAMES = {
    "parse_valid_full_pipeline",
    "parse_rejects_empty_and_missing_from",
    "parse_rejects_zero_limit_and_unknown_stage",
    "validator_rejects_unknown_field_and_type_mismatch",
    "optimizer_pushes_filter_before_sort",
    "optimizer_fuses_consecutive_limits",
    "executor_filters_sorts_and_projects",
    "executor_counting_sink_and_limit",
    "executor_reports_missing_source",
    "integration_table_and_csv_pipeline",
    "integration_json_lines_output",
    "integration_error_renders_diagnostic",
}
BASELINE_VISIBLE_TESTS = len(BASELINE_TEST_NAMES)
MIN_NEW_TESTS = 3
EXPECTED_HIDDEN_TESTS = 5

HIDDEN_ORACLE_RS = r"""use pipeline_core::{
    parse_query, ErrorKind, ErrorStage, ExecutionContext, PipelineError, PipelineResult, Record,
    Value,
};
use pipeline_executor::{CountingSink, Executor, MemorySource, ResultSink, VecSink};
use pipeline_planner::{
    DefaultPlanner, FieldType, Optimizer, Planner, Schema, SchemaValidator, StrictValidator,
    StructuralValidator,
};
use pipeline_reporter::{
    render_diagnostic, CsvFormatter, JsonLinesFormatter, PipelineRunner, SummaryFormatter,
    TableFormatter,
};

fn build_rows() -> MemorySource {
    MemorySource::new().with_table(
        "metrics",
        vec![
            Record::new()
                .with_field("service", Value::Str("api".to_string()))
                .with_field("status", Value::Str("ok".to_string()))
                .with_field("latency_ms", Value::Int(150)),
            Record::new()
                .with_field("service", Value::Str("worker".to_string()))
                .with_field("status", Value::Str("ok".to_string()))
                .with_field("latency_ms", Value::Int(40)),
            Record::new()
                .with_field("service", Value::Str("ingest".to_string()))
                .with_field("status", Value::Str("ok".to_string()))
                .with_field("latency_ms", Value::Int(280)),
            Record::new()
                .with_field("service", Value::Str("auth".to_string()))
                .with_field("status", Value::Str("err".to_string()))
                .with_field("latency_ms", Value::Int(500)),
            Record::new()
                .with_field("service", Value::Str("edge".to_string()))
                .with_field("status", Value::Str("ok".to_string()))
                .with_field("latency_ms", Value::Int(95)),
        ],
    )
}

fn build_schema() -> Schema {
    Schema::new()
        .with_field("service", FieldType::Str)
        .with_field("status", FieldType::Str)
        .with_field("latency_ms", FieldType::Int)
}

#[test]
fn oracle_hidden_error_context_and_span_propagation() {
    let empty_err = parse_query("   \n  ").expect_err("empty query must fail");
    assert_eq!(empty_err.kind, ErrorKind::EmptyPipeline);
    assert_eq!(empty_err.context.stage, ErrorStage::Parse);

    let limit_err = parse_query("FROM metrics | LIMIT 0").expect_err("LIMIT 0 must fail");
    assert_eq!(limit_err.kind, ErrorKind::InvalidLimit);
    assert_eq!(limit_err.context.stage, ErrorStage::Parse);
    let lim_span = limit_err.context.span.expect("LIMIT 0 error must have span");
    assert_eq!(lim_span.line, 1);
    assert!(lim_span.column > 1);

    let query = "FROM metrics\n| WHERE ghost_col == 42";
    let ast = parse_query(query).expect("syntax is valid");
    assert_eq!(ast.stages.len(), 2);
    assert_eq!(ast.stages[1].span.line, 2);

    let ctx = ExecutionContext::new("req-span").with_strict_types(true);
    let err = StrictValidator
        .validate(&ast, &build_schema(), &ctx)
        .expect_err("unknown field must fail");
    assert_eq!(err.kind, ErrorKind::UnknownField);
    assert_eq!(err.context.stage, ErrorStage::Validate);
    assert_eq!(err.context.field.as_deref(), Some("ghost_col"));
    let val_span = err.context.span.expect("validation error must carry span");
    assert_eq!(val_span.line, 2);

    let rendered_err = err.to_string();
    assert!(rendered_err.contains("[VALIDATE:UNKNOWN_FIELD]"), "got: {rendered_err}");
    assert!(rendered_err.contains("at 2:"), "got: {rendered_err}");
    assert!(rendered_err.contains("(field: ghost_col)"), "got: {rendered_err}");

    let diag = render_diagnostic(&err, Some(query));
    assert_eq!(diag.stage, ErrorStage::Validate);
    assert_eq!(diag.kind, ErrorKind::UnknownField);
    assert_eq!(
        diag.location.as_deref(),
        Some(format!("{}:{}", val_span.line, val_span.column).as_str())
    );
    let snippet = diag.snippet.expect("snippet must be generated");
    assert!(snippet.contains("| WHERE ghost_col == 42"), "snippet={snippet}");
    assert!(snippet.contains('^'), "snippet missing caret: {snippet}");
}

#[test]
fn oracle_hidden_strict_types_vs_lenient_execution() {
    let schema = Schema::new().with_field("score", FieldType::Int);
    let source = MemorySource::new().with_table(
        "events",
        vec![Record::new().with_field("score", Value::Str("high".to_string()))],
    );

    let ast = parse_query("FROM events | WHERE score > 10").expect("parse");
    let strict_ctx = ExecutionContext::new("req-strict").with_strict_types(true);
    let plan = DefaultPlanner::default()
        .plan(&ast, &schema, &strict_ctx)
        .expect("plan");

    let mut strict_sink = VecSink::new();
    let err = Executor::new()
        .execute(&plan, &source, &mut strict_sink, &strict_ctx)
        .expect_err("strict execution must reject Int vs Str comparison");
    assert_eq!(err.kind, ErrorKind::TypeMismatch);
    assert_eq!(err.context.stage, ErrorStage::Execute);
    assert_eq!(err.context.field.as_deref(), Some("score"));

    let lenient_ctx = ExecutionContext::new("req-lenient").with_strict_types(false);
    let mut lenient_sink = VecSink::new();
    let summary = Executor::new()
        .execute(&plan, &source, &mut lenient_sink, &lenient_ctx)
        .expect("lenient execution should succeed with 0 matches");
    assert_eq!(summary.rows_emitted, 0);
    assert!(lenient_sink.is_flushed());
}

struct TrackingSink {
    rows: Vec<Record>,
    flush_calls: usize,
    last_req_id: String,
}

impl ResultSink<Record> for TrackingSink {
    fn emit(&mut self, item: Record, ctx: &ExecutionContext) -> PipelineResult<()> {
        self.last_req_id = ctx.request_id.clone();
        self.rows.push(item);
        Ok(())
    }

    fn flush(&mut self, ctx: &ExecutionContext) -> PipelineResult<()> {
        self.last_req_id = ctx.request_id.clone();
        self.flush_calls += 1;
        Ok(())
    }
}

#[test]
fn oracle_hidden_generic_sink_max_rows_and_flush() {
    let ctx_str = ExecutionContext::new("req-generic");
    let mut string_sink: VecSink<String> = VecSink::new();
    string_sink
        .emit("custom-item".to_string(), &ctx_str)
        .expect("generic emit");
    assert!(!string_sink.is_flushed());
    string_sink.flush(&ctx_str).expect("generic flush");
    assert!(string_sink.is_flushed());
    assert_eq!(string_sink.records(), &["custom-item".to_string()]);

    let ast = parse_query("FROM metrics | SORT latency_ms DESC").expect("parse");
    let ctx_cap = ExecutionContext::new("req-cap").with_max_rows(2);
    let plan = DefaultPlanner::default()
        .plan(&ast, &build_schema(), &ctx_cap)
        .expect("plan");

    let mut sink = TrackingSink {
        rows: Vec::new(),
        flush_calls: 0,
        last_req_id: String::new(),
    };
    let summary = Executor::new()
        .execute(&plan, &build_rows(), &mut sink, &ctx_cap)
        .expect("capped exec");
    assert_eq!(summary.rows_scanned, 5);
    assert_eq!(summary.rows_emitted, 2);
    assert!(summary.truncated_by_context);
    assert_eq!(sink.rows.len(), 2);
    assert_eq!(sink.flush_calls, 1);
    assert_eq!(sink.last_req_id, "req-cap");

    let ctx_wide = ExecutionContext::new("req-wide").with_max_rows(10);
    let mut counting = CountingSink::new();
    let wide_summary = Executor::new()
        .execute(&plan, &build_rows(), &mut counting, &ctx_wide)
        .expect("wide exec");
    assert_eq!(wide_summary.rows_emitted, 5);
    assert!(!wide_summary.truncated_by_context);
    assert_eq!(counting.count(), 5);
    assert!(counting.is_flushed());
}

#[test]
fn oracle_hidden_runner_end_to_end_and_formatters() {
    let runner = PipelineRunner::new();
    let schema = build_schema();
    let source = build_rows();
    let ctx = ExecutionContext::new("trace-99")
        .with_max_rows(2)
        .with_strict_types(true);

    let query = r#"FROM metrics | SORT latency_ms DESC | WHERE status == "ok" | SELECT service, latency_ms | LIMIT 10 | LIMIT 3"#;

    let csv = runner
        .run(query, &schema, &source, &CsvFormatter, &ctx)
        .expect("csv run");
    assert_eq!(csv.request_id, "trace-99");
    assert_eq!(csv.summary.rows_emitted, 2);
    assert!(csv.summary.truncated_by_context);
    let lines: Vec<&str> = csv.rendered.lines().collect();
    assert_eq!(lines, vec!["latency_ms,service", "280,ingest", "150,api"]);

    let table = runner
        .run(query, &schema, &source, &TableFormatter, &ctx)
        .expect("table run");
    assert_eq!(table.request_id, "trace-99");
    assert!(table.rendered.contains("ingest"));

    let jsonl = runner
        .run(query, &schema, &source, &JsonLinesFormatter, &ctx)
        .expect("jsonl run");
    assert_eq!(jsonl.rendered.lines().count(), 2);

    let summary = runner
        .run(query, &schema, &source, &SummaryFormatter, &ctx)
        .expect("summary run");
    assert!(summary.rendered.contains("emitted=2"));

    // Verify Optimizer accepts &ExecutionContext cleanly.
    let ast = parse_query(query).expect("parse");
    let plan = DefaultPlanner::default()
        .plan(&ast, &schema, &ctx)
        .expect("plan");
    let opt = Optimizer::default_pipeline()
        .optimize(plan, &ctx)
        .expect("optimize");
    assert!(!opt.steps.is_empty());
}

struct FailingSink {
    fail_on_flush: bool,
}

impl ResultSink<Record> for FailingSink {
    fn emit(&mut self, _item: Record, _ctx: &ExecutionContext) -> PipelineResult<()> {
        if !self.fail_on_flush {
            return Err(PipelineError::new(
                ErrorKind::SinkFailure,
                ErrorStage::Execute,
                "emit rejected",
            ));
        }
        Ok(())
    }

    fn flush(&mut self, _ctx: &ExecutionContext) -> PipelineResult<()> {
        if self.fail_on_flush {
            return Err(PipelineError::new(
                ErrorKind::SinkFailure,
                ErrorStage::Execute,
                "flush rejected",
            ));
        }
        Ok(())
    }
}

#[test]
fn oracle_hidden_sink_failure_propagation_and_missing_source() {
    let ctx = ExecutionContext::new("req-fail");
    let ast = parse_query("FROM metrics | WHERE unknown_ok == 1").expect("parse");
    StructuralValidator
        .validate(&ast, &Schema::new(), &ctx)
        .expect("structural validator ignores column schema");

    let valid_ast = parse_query("FROM metrics | LIMIT 2").expect("parse");
    let plan = DefaultPlanner::default()
        .plan(&valid_ast, &build_schema(), &ctx)
        .expect("plan");

    let mut fail_emit = FailingSink { fail_on_flush: false };
    let emit_err = Executor::new()
        .execute(&plan, &build_rows(), &mut fail_emit, &ctx)
        .expect_err("emit failure must propagate");
    assert_eq!(emit_err.kind, ErrorKind::SinkFailure);
    assert_eq!(emit_err.context.stage, ErrorStage::Execute);

    let mut fail_flush = FailingSink { fail_on_flush: true };
    let flush_err = Executor::new()
        .execute(&plan, &build_rows(), &mut fail_flush, &ctx)
        .expect_err("flush failure must propagate");
    assert_eq!(flush_err.kind, ErrorKind::SinkFailure);

    let missing_ast = parse_query("FROM absent_table | LIMIT 1").expect("parse");
    let missing_plan = DefaultPlanner::new(StructuralValidator)
        .plan(&missing_ast, &Schema::new(), &ctx)
        .expect("plan");
    let mut sink = VecSink::new();
    let missing_err = Executor::new()
        .execute(&missing_plan, &build_rows(), &mut sink, &ctx)
        .expect_err("missing table must fail");
    assert_eq!(missing_err.kind, ErrorKind::MissingSource);
    assert_eq!(missing_err.context.stage, ErrorStage::Execute);
}
"""


def _parse_cargo_tests(stdout: str) -> tuple[list[str], list[str]]:
    passed: list[str] = []
    failed: list[str] = []
    for line in stdout.splitlines():
        m = re.match(r"^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED)\s*$", line.strip())
        if m:
            name, status = m.group(1), m.group(2)
            if status == "ok":
                passed.append(name)
            else:
                failed.append(name)
    return passed, failed


def _run_clippy(sandbox: Path, env: dict[str, str]) -> tuple[bool, int, list[str]]:
    proc = subprocess.run(
        [
            "cargo",
            "clippy",
            "--workspace",
            "--all-targets",
            "--offline",
            "--message-format=json",
            "--",
            "-D",
            "warnings",
        ],
        cwd=sandbox,
        env=env,
        capture_output=True,
        text=True,
        timeout=90,
    )
    warnings = 0
    errs: list[str] = []
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            continue
        if obj.get("reason") != "compiler-message":
            continue
        msg = obj.get("message", {})
        level = msg.get("level", "")
        text = msg.get("message", "")
        if level in ("warning", "error") and not text.startswith("aborting due to"):
            warnings += 1
            if len(errs) < 6:
                code = (msg.get("code") or {}).get("code", level)
                errs.append(f"clippy[{code}]: {text}")
    ok = proc.returncode == 0 and warnings == 0
    if not ok and not errs:
        errs.append(f"cargo clippy failed (rc={proc.returncode}): {proc.stderr.strip()[:300]}")
        warnings = max(warnings, 1)
    return ok, warnings, errs


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    compiler_ok = False
    vis_passed = 0
    vis_total = 0
    hid_passed = 0
    hid_total = EXPECTED_HIDDEN_TESTS
    new_tests_added = 0
    lint_ok = False
    lint_warnings = 0

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho15_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", ".agents", "target"),
        )
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = str(Path(td) / "target")

        # 1. Visible workspace tests (and compilation check)
        try:
            vis_proc = subprocess.run(
                ["cargo", "test", "--workspace", "--offline"],
                cwd=sandbox,
                env=env,
                capture_output=True,
                text=True,
                timeout=90,
            )
            vis_rc = vis_proc.returncode
            vis_stdout = vis_proc.stdout or ""
            vis_stderr = vis_proc.stderr or ""
        except subprocess.TimeoutExpired:
            vis_rc = 124
            vis_stdout = ""
            vis_stderr = "cargo test timed out"

        passed_list, failed_list = _parse_cargo_tests(vis_stdout)
        vis_passed = len(passed_list)
        vis_total = len(passed_list) + len(failed_list)
        compiler_ok = vis_rc == 0 or vis_total > 0

        short_passed = {name.rsplit("::", 1)[-1] for name in passed_list}
        missing_baseline = sorted(BASELINE_TEST_NAMES - short_passed)
        vis_ok = (
            vis_rc == 0
            and len(failed_list) == 0
            and len(missing_baseline) == 0
            and vis_passed >= BASELINE_VISIBLE_TESTS
        )
        if not vis_ok:
            if missing_baseline:
                errors.append(f"Missing or failing baseline tests: {', '.join(missing_baseline[:6])}")
            else:
                errors.append(f"Visible cargo test failed (rc={vis_rc}): {(vis_stderr or vis_stdout).strip()[-350:]}")

        new_tests_added = max(0, vis_passed - BASELINE_VISIBLE_TESTS)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added workspace tests, found {new_tests_added}")

        # 2. Static analysis: cargo clippy --workspace --all-targets --offline -- -D warnings
        lint_ok, lint_warnings, lint_errs = _run_clippy(sandbox, env)
        if not lint_ok:
            errors.extend(lint_errs)

        # 3. Independent hidden v2 contract tests (strictly inside isolated sandbox)
        hidden_path = sandbox / "crates" / "pipeline-reporter" / "tests" / "oracle_hidden_contract.rs"
        hidden_path.write_text(HIDDEN_ORACLE_RS, encoding="utf-8")
        try:
            hid_proc = subprocess.run(
                [
                    "cargo",
                    "test",
                    "--offline",
                    "-p",
                    "pipeline-reporter",
                    "--test",
                    "oracle_hidden_contract",
                ],
                cwd=sandbox,
                env=env,
                capture_output=True,
                text=True,
                timeout=90,
            )
            hid_rc = hid_proc.returncode
            hid_stdout = hid_proc.stdout or ""
            hid_stderr = hid_proc.stderr or ""
        except subprocess.TimeoutExpired:
            hid_rc = 124
            hid_stdout = ""
            hid_stderr = "hidden contract tests timed out"

        hid_pass_list, hid_fail_list = _parse_cargo_tests(hid_stdout)
        hid_passed = len(hid_pass_list)
        hid_total = max(EXPECTED_HIDDEN_TESTS, len(hid_pass_list) + len(hid_fail_list))
        hid_ok = (
            hid_rc == 0
            and hid_passed >= EXPECTED_HIDDEN_TESTS
            and len(hid_fail_list) == 0
        )
        if not hid_ok:
            errors.append(
                f"Hidden contract tests failed ({hid_passed}/{hid_total}, rc={hid_rc}): "
                f"{(hid_stderr or hid_stdout).strip()[-350:]}"
            )
        hidden_path.unlink(missing_ok=True)

    passed = compiler_ok and lint_ok and vis_ok and hid_ok and new_tests_added >= MIN_NEW_TESTS
    return {
        "oracle_passed": passed,
        "compiler_ok": compiler_ok,
        "tests_passed": vis_passed + hid_passed,
        "tests_total": vis_total + hid_total,
        "visible_tests_passed": vis_passed,
        "visible_tests_total": vis_total,
        "hidden_tests_passed": hid_passed,
        "hidden_tests_total": hid_total,
        "new_tests_added": new_tests_added,
        "lint_ok": lint_ok,
        "lint_warnings": lint_warnings,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
