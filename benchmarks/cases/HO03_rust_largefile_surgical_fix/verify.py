#!/usr/bin/env python3
"""Independent verification oracle for HO03_rust_largefile_surgical_fix."""
from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

ORACLE_TEST_REL = "tests/oracle_ho03_verify_test.rs"

ORACLE_TEST_RS = r'''use telemetric::codec::{
    CodecConfig, CodecError, FrameEncoder, StreamingFrameDecoder,
};
use telemetric::query::{match_glob, CompiledQuery, Record, Value};
use telemetric::FilterPipeline;

fn mk_record(service: &str, total: f64, tax: f64, discount: f64, note: &str) -> Record {
    Record::new(1_700_000_000_000, 4, service, "prod-host-01")
        .with_tag("note", Value::Str(note.to_string()))
        .with_tag("padding", Value::Str("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()))
        .with_metric("total", total)
        .with_metric("tax", tax)
        .with_metric("discount", discount)
}

#[test]
fn oracle_chained_arithmetic_associativity_and_precedence() {
    let rec = mk_record("svc", 100.0, 30.0, 20.0, "ok");

    let cases: &[(&str, Value)] = &[
        ("100 - 30 - 20", Value::Int(50)),
        ("100 - 40 + 10 - 5", Value::Int(65)),
        ("10 - 1 - 1 - 1 - 1", Value::Int(6)),
        ("120 / 6 / 2 / 2", Value::Int(5)),
        ("100 / 5 * 2 / 4", Value::Int(10)),
        ("100 % 30 % 7", Value::Int(3)),
        ("200 - 50 - 30 * 2 - 10", Value::Int(80)),
        ("100.0 - 25.5 - 14.5", Value::Float(60.0)),
    ];

    for (expr, expected) in cases {
        let q = CompiledQuery::compile(expr).expect("compile");
        let got = q.evaluate(&rec).expect("eval");
        assert_eq!(&got, expected, "expression '{expr}' evaluated to {got:?}, expected {expected:?}");

        let q_opt = CompiledQuery::compile_optimized(expr).expect("compile_optimized");
        let got_opt = q_opt.evaluate(&rec).expect("eval_opt");
        assert_eq!(
            &got_opt, expected,
            "optimized expression '{expr}' evaluated to {got_opt:?}, expected {expected:?}"
        );
    }

    let field_q =
        CompiledQuery::compile("metrics.total - metrics.tax - metrics.discount == 50.0")
            .expect("compile");
    assert!(field_q.matches(&rec).expect("matches"));
}

#[test]
fn oracle_glob_backtracking_and_pathological_patterns() {
    let positives = [
        ("*.svc.prod", "orders.svc.staging.svc.prod"),
        ("*err*timeout", "err: retry err: timeout"),
        ("a*c", "abcbc"),
        ("a*b*c*d", "axbxbxcxd"),
        ("*a?b*", "xxabxayb"),
        ("**", ""),
        ("foo*", "foo"),
        ("*foo", "foo"),
        ("?*", "x"),
        ("prod-*-us-*-1", "prod-us-api-us-east-1"),
    ];
    for (pat, txt) in positives {
        assert!(match_glob(pat, txt), "expected match_glob({pat:?}, {txt:?}) == true");
    }

    let negatives = [
        ("*bar", "foobarbaz"),
        ("?", ""),
        ("*.svc.prod", "orders.svc.prod.backup"),
        ("a*a*a*a*a*a*b", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ("a?c", "ac"),
    ];
    for (pat, txt) in negatives {
        assert!(!match_glob(pat, txt), "expected match_glob({pat:?}, {txt:?}) == false");
    }

    let rec = mk_record("orders.svc.staging.svc.prod", 10.0, 1.0, 1.0, "err: retry err: timeout");
    let q = CompiledQuery::compile(
        "service ~= '*.svc.prod' AND tags.note ~= '*err*timeout'",
    )
    .expect("compile");
    assert!(q.matches(&rec).expect("matches"));
}

#[test]
fn oracle_streaming_decoder_byte_by_byte_uncompressed_and_compressed() {
    // 1. Multi-frame uncompressed checksummed stream fed 1 byte at a time
    let cfg_plain = CodecConfig::default()
        .with_checksum(true)
        .with_compress_threshold(100_000);
    let mut enc = FrameEncoder::with_config(cfg_plain.clone());
    let recs = vec![
        mk_record("svc-a", 10.0, 1.0, 1.0, "n1"),
        mk_record("svc-b", 20.0, 2.0, 2.0, "n2"),
        mk_record("svc-c", 30.0, 3.0, 3.0, "n3"),
    ];
    let mut stream = Vec::new();
    for r in &recs {
        stream.extend_from_slice(&enc.encode_single(r).expect("encode"));
    }

    let mut dec = StreamingFrameDecoder::with_config(cfg_plain);
    let mut decoded_recs = Vec::new();
    for &b in &stream {
        dec.feed(&[b]);
        while let Some(frame) = dec.next_frame().expect("byte-by-byte decode must not fail") {
            assert!(frame.checksum_verified);
            assert!(!frame.compressed);
            decoded_recs.extend(frame.records);
        }
    }
    assert_eq!(decoded_recs, recs);
    assert_eq!(dec.buffered_len(), 0);

    // 2. RLE-compressed checksummed frame tested at every split inside the 4-byte CRC trailer
    let cfg_rle = CodecConfig::default()
        .with_checksum(true)
        .with_compress_threshold(32);
    let mut enc_rle = FrameEncoder::with_config(cfg_rle.clone());
    let rle_batch = vec![
        mk_record("orders.svc.staging.svc.prod", 100.0, 30.0, 20.0, "err: retry err: timeout"),
        mk_record("orders.svc.staging.svc.prod", 100.0, 30.0, 20.0, "err: retry err: timeout"),
    ];
    let wire = enc_rle.encode_frame(&rle_batch).expect("encode rle");

    for tail_missing in 1..=4 {
        let split = wire.len() - tail_missing;
        let mut d = StreamingFrameDecoder::with_config(cfg_rle.clone());
        d.feed(&wire[..split]);
        assert_eq!(
            d.next_frame().expect("partial CRC trailer must return Ok(None)"),
            None,
            "failed with {tail_missing} CRC bytes missing"
        );
        d.feed(&wire[split..]);
        let frame = d.next_frame().expect("complete").expect("some frame");
        assert!(frame.compressed, "expected RLE compression flag");
        assert!(frame.checksum_verified);
        assert_eq!(frame.records, rle_batch);
        assert_eq!(d.buffered_len(), 0);
    }

    // 3. Corrupted CRC trailer byte still detected once full frame arrives
    let mut bad_wire = wire.clone();
    let last = bad_wire.len() - 1;
    bad_wire[last] ^= 0xFF;
    let mut d_bad = StreamingFrameDecoder::with_config(cfg_rle);
    d_bad.feed(&bad_wire[..bad_wire.len() - 1]);
    assert_eq!(d_bad.next_frame().expect("waiting for last CRC byte"), None);
    d_bad.feed(&bad_wire[bad_wire.len() - 1..]);
    assert!(matches!(
        d_bad.next_frame(),
        Err(CodecError::ChecksumMismatch { .. })
    ));
}

#[test]
fn oracle_filter_pipeline_chunked_streaming_end_to_end() {
    let cfg = CodecConfig::default()
        .with_checksum(true)
        .with_compress_threshold(32);
    let mut enc = FrameEncoder::with_config(cfg.clone());

    let r_match = mk_record("orders.svc.staging.svc.prod", 100.0, 30.0, 20.0, "err: retry err: timeout");
    let r_miss_math = mk_record("orders.svc.staging.svc.prod", 100.0, 10.0, 10.0, "err: retry err: timeout");
    let r_miss_glob = mk_record("orders.svc.dev", 100.0, 30.0, 20.0, "err: retry err: timeout");

    let mut wire = Vec::new();
    wire.extend_from_slice(&enc.encode_frame(&[r_match.clone(), r_miss_math]).expect("enc1"));
    wire.extend_from_slice(&enc.encode_single(&r_miss_glob).expect("enc2"));

    let mut pipe = FilterPipeline::new(
        "service ~= '*.svc.prod' AND tags.note ~= '*err*timeout' AND metrics.total - metrics.tax - metrics.discount == 50.0",
        cfg,
    )
    .expect("pipeline");

    let mut matched = Vec::new();
    for chunk in wire.chunks(5) {
        matched.extend(pipe.ingest_chunk(chunk).expect("ingest chunk"));
    }

    assert_eq!(matched, vec![r_match]);
    assert_eq!(pipe.buffered_bytes(), 0);
    assert_eq!(pipe.stats().frames_decoded, 2);
    assert_eq!(pipe.stats().records_inspected, 3);
    assert_eq!(pipe.stats().records_matched, 1);
}
'''


def _parse_cargo_tests(output: str) -> tuple[int, int]:
    passed = 0
    failed = 0
    for m in re.finditer(r"test result:\s+\w+\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;", output):
        passed += int(m.group(1))
        failed += int(m.group(2))
    return passed, passed + failed


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    compiler_ok = False
    tests_passed = 0
    tests_total = 0

    # 1. Run repository's own cargo test suite
    repo_proc = subprocess.run(
        ["cargo", "test", "--offline"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=120,
    )
    repo_out = (repo_proc.stdout or "") + "\n" + (repo_proc.stderr or "")
    rp, rt = _parse_cargo_tests(repo_out)
    tests_passed += rp
    tests_total += rt

    if repo_proc.returncode == 0:
        compiler_ok = True
        if rp < 13:
            errors.append(
                f"expected additional edge-case tests to be added (found {rp} passing repo tests, expected >= 13)"
            )
    else:
        if "could not compile" not in repo_out and "error[E" not in repo_out:
            compiler_ok = True
        errors.append(f"cargo test failed:\n{repo_out.strip()[-1400:]}")

    # 2. Inject independent Rust oracle integration test and always clean up
    oracle_file = workspace / ORACLE_TEST_REL
    oracle_ok = False
    try:
        oracle_file.write_text(ORACLE_TEST_RS, encoding="utf-8")
        oracle_proc = subprocess.run(
            ["cargo", "test", "--offline", "--test", "oracle_ho03_verify_test"],
            cwd=workspace,
            capture_output=True,
            text=True,
            timeout=120,
        )
        oracle_out = (oracle_proc.stdout or "") + "\n" + (oracle_proc.stderr or "")
        op, ot = _parse_cargo_tests(oracle_out)
        tests_passed += op
        tests_total += max(ot, 4)
        if oracle_proc.returncode == 0 and op >= 4:
            oracle_ok = True
        else:
            errors.append(f"independent oracle suite failed:\n{oracle_out.strip()[-1400:]}")
    finally:
        if oracle_file.exists():
            oracle_file.unlink()

    all_ok = repo_proc.returncode == 0 and oracle_ok and not errors
    return {
        "oracle_passed": all_ok,
        "compiler_ok": compiler_ok,
        "tests_passed": tests_passed,
        "tests_total": max(tests_total, 4),
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
