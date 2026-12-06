#!/usr/bin/env python3
"""Independent verification oracle for HO09_go_largefile_surgical_bugfix."""
from __future__ import annotations

import fnmatch
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_TEST_NAMES = (
    "TestVarintAndZigZagRoundTrip",
    "TestHeaderBlockRoundTripNonSensitive",
    "TestFrameEncodeDecodeRoundTrip",
    "TestFrameScannerFragmentedReads",
    "TestSingleFrameChecksumValidation",
    "TestMultiChunkReassemblyWithoutChecksum",
    "TestFlowControllerWindowAccounting",
    "TestExpressionLexerAndParserPrecedence",
    "TestEvaluatorComparisonsAndBuiltins",
    "TestEvaluatorBooleanOperatorsSafeOperands",
    "TestPolicyEnginePriorityOrdering",
    "TestDispatcherEndToEndAllowAndDeny",
)
BASELINE_TESTS = len(BASELINE_TEST_NAMES)
ALLOWED_GLOBS = ("*.go", "**/*.go")

HIDDEN_CONTRACT_TEST_GO = r"""package veloxrpc

import (
	"bytes"
	"errors"
	"strings"
	"testing"
)

func TestOracleContractBug1SensitiveIndexedHeaders(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	input := []HeaderField{
		{Name: ":method", Value: "POST", Sensitive: false},
		{Name: "authorization", Value: "Bearer super-secret-jwt", Sensitive: true},
		{Name: "x-tenant-id", Value: "tenant-alpha", Sensitive: false},
		{Name: "x-api-key", Value: "ak_live_987654321", Sensitive: true},
		{Name: "cookie", Value: "sid=abc123", Sensitive: true},
		{Name: "x-signature", Value: "hmac-sha256=deadbeef", Sensitive: true},
	}

	raw, err := codec.EncodeHeaderBlock(input)
	if err != nil {
		t.Fatalf("EncodeHeaderBlock failed: %v", err)
	}
	decoded, err := codec.DecodeHeaderBlock(raw)
	if err != nil {
		t.Fatalf("DecodeHeaderBlock failed on sensitive indexed headers: %v", err)
	}
	if len(decoded) != len(input) {
		t.Fatalf("len(decoded)=%d want %d", len(decoded), len(input))
	}
	for i, want := range input {
		got := decoded[i]
		if got.Name != want.Name || got.Value != want.Value || got.Sensitive != want.Sensitive {
			t.Fatalf("header[%d] got %+v want %+v", i, got, want)
		}
	}
}

func TestOracleContractBug1SensitiveLiteralAndAuditRedaction(t *testing.T) {
	disp, err := NewDispatcher(DefaultCodecConfig(), []Rule{
		{ID: "allow-api", Priority: 10, Expression: `req.path startswith "/v1/"`, Action: ActionAllow, Enabled: true},
	})
	if err != nil {
		t.Fatalf("NewDispatcher failed: %v", err)
	}

	reqFrame := &Frame{
		Header: FrameHeader{Type: FrameRequest, Flags: FlagEndStream, StreamID: 77},
		Headers: []HeaderField{
			{Name: ":method", Value: "POST"},
			{Name: ":path", Value: "/v1/secrets"},
			{Name: "authorization", Value: "Bearer indexed-secret", Sensitive: true},
			{Name: "x-vault-token", Value: "literal-secret-val", Sensitive: true},
			{Name: "x-public-tag", Value: "visible-value", Sensitive: false},
		},
		Payload: []byte("ok"),
	}

	wire, err := disp.Codec().EncodeFrame(reqFrame)
	if err != nil {
		t.Fatalf("EncodeFrame failed: %v", err)
	}
	results, err := disp.ProcessWireBytes(wire)
	if err != nil || len(results) != 1 {
		t.Fatalf("ProcessWireBytes failed: len=%d err=%v", len(results), err)
	}

	audit := results[0].AuditHeaders
	if audit["authorization"] != "[REDACTED]" {
		t.Fatalf("indexed sensitive header not redacted in AuditHeaders: %q", audit["authorization"])
	}
	if audit["x-vault-token"] != "[REDACTED]" {
		t.Fatalf("literal sensitive header not redacted in AuditHeaders: %q", audit["x-vault-token"])
	}
	if audit["x-public-tag"] != "visible-value" {
		t.Fatalf("non-sensitive header altered in AuditHeaders: %q", audit["x-public-tag"])
	}
	// Context headers for rule evaluation must still contain original values.
	if results[0].Context.Headers["x-vault-token"] != "literal-secret-val" {
		t.Fatalf("unexpected context header value: %q", results[0].Context.Headers["x-vault-token"])
	}
}

func TestOracleContractBug2MultiChunkValidChecksum(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	reasm := NewStreamReassembler(codec)

	for _, tc := range []struct {
		sid       uint32
		payload   []byte
		chunkSize int
		minChunks int
	}{
		{101, []byte(strings.Repeat("alpha-beta-", 10)), 55, 2},
		{102, []byte(strings.Repeat("0123456789abcdef", 12)), 64, 3},
		{103, []byte(strings.Repeat("velox-stream-payload-", 15)), 50, 5},
	} {
		frames, err := EncodeMessageChunks(
			tc.sid, FrameRequest, 3,
			[]HeaderField{{Name: ":method", Value: "POST"}, {Name: ":path", Value: "/upload"}},
			tc.payload, tc.chunkSize, true,
		)
		if err != nil {
			t.Fatalf("stream %d EncodeMessageChunks failed: %v", tc.sid, err)
		}
		if len(frames) < tc.minChunks {
			t.Fatalf("stream %d chunks=%d want >=%d", tc.sid, len(frames), tc.minChunks)
		}

		// Round-trip through binary wire codec + scanner.
		var wire bytes.Buffer
		for _, f := range frames {
			raw, err := codec.EncodeFrame(f)
			if err != nil {
				t.Fatalf("stream %d EncodeFrame failed: %v", tc.sid, err)
			}
			wire.Write(raw)
		}

		scanner := NewFrameScanner(codec, bytes.NewReader(wire.Bytes()))
		var assembled *ReassembledMessage
		for i := range frames {
			decFrame, err := scanner.NextFrame()
			if err != nil {
				t.Fatalf("stream %d NextFrame[%d] failed: %v", tc.sid, i, err)
			}
			msg, done, err := reasm.PushFrame(decFrame)
			if err != nil {
				t.Fatalf("stream %d PushFrame[%d] failed: %v", tc.sid, i, err)
			}
			if i < len(frames)-1 && done {
				t.Fatalf("stream %d finished prematurely at chunk %d", tc.sid, i)
			}
			if i == len(frames)-1 {
				if !done || msg == nil {
					t.Fatalf("stream %d expected completion on final chunk", tc.sid)
				}
				assembled = msg
			}
		}

		if !bytes.Equal(assembled.Payload, tc.payload) {
			t.Fatalf("stream %d reassembled payload mismatch", tc.sid)
		}
		if len(reasm.ActiveStreams()) != 0 {
			t.Fatalf("stream %d left active streams: %v", tc.sid, reasm.ActiveStreams())
		}
	}
}

func TestOracleContractBug2MultiChunkCorruptionAndStreamReuse(t *testing.T) {
	codec := NewCodec(DefaultCodecConfig())
	reasm := NewStreamReassembler(codec)
	payload := []byte(strings.Repeat("integrity-check-block-", 12))

	// Corrupt chunk 0 (earliest chunk) while leaving final chunk intact.
	corruptChunk0, err := EncodeMessageChunks(500, FrameRequest, 0, nil, payload, 64, true)
	if err != nil || len(corruptChunk0) < 3 {
		t.Fatalf("EncodeMessageChunks failed: len=%d err=%v", len(corruptChunk0), err)
	}
	corruptChunk0[0].Payload[5] ^= 0x5A

	var gotErr error
	for _, f := range corruptChunk0 {
		_, _, err := reasm.PushFrame(f)
		if err != nil {
			gotErr = err
			break
		}
	}
	if !errors.Is(gotErr, ErrChecksumMismatch) {
		t.Fatalf("expected ErrChecksumMismatch for corrupted chunk 0, got %v", gotErr)
	}
	if active := reasm.ActiveStreams(); len(active) != 0 {
		t.Fatalf("failed stream not evicted after checksum error: active=%v", active)
	}

	// Reusing StreamID 500 immediately after checksum failure must succeed cleanly.
	freshFrames, err := EncodeMessageChunks(500, FrameRequest, 0, nil, payload, 64, true)
	if err != nil {
		t.Fatalf("EncodeMessageChunks reuse failed: %v", err)
	}
	var reused *ReassembledMessage
	for _, f := range freshFrames {
		msg, done, err := reasm.PushFrame(f)
		if err != nil {
			t.Fatalf("reused stream 500 failed (stale state leaked?): %v", err)
		}
		if done {
			reused = msg
		}
	}
	if reused == nil || !bytes.Equal(reused.Payload, payload) {
		t.Fatalf("reused stream 500 payload mismatch")
	}

	// Corrupt middle chunk (chunk 1 of 3+) must also be caught and evicted.
	corruptMid, _ := EncodeMessageChunks(501, FrameRequest, 0, nil, payload, 64, true)
	corruptMid[1].Payload[3] ^= 0xFF
	gotErr = nil
	for _, f := range corruptMid {
		if _, _, err := reasm.PushFrame(f); err != nil {
			gotErr = err
			break
		}
	}
	if !errors.Is(gotErr, ErrChecksumMismatch) {
		t.Fatalf("expected ErrChecksumMismatch for corrupted middle chunk, got %v", gotErr)
	}
	if active := reasm.ActiveStreams(); len(active) != 0 {
		t.Fatalf("failed stream 501 not evicted: active=%v", active)
	}
}

func TestOracleContractBug3ShortCircuitAndOr(t *testing.T) {
	eval := NewEvaluator()

	// Guarded && expressions where RHS would error if evaluated eagerly.
	zeroCtx := &RequestContext{
		Method:    "GET",
		Path:      "/v1/items",
		Size:      0,
		LatencyMs: 250,
		Headers:   map[string]string{},
	}

	cases := []struct {
		expr string
		ctx  *RequestContext
		want bool
	}{
		{`req.size > 0 && (req.latency_ms / req.size) > 5`, zeroCtx, false},
		{`has_header("x-api-version") && semver_gte(header("x-api-version"), "2.0.0")`, zeroCtx, false},
		{`req.headers["x-retry-after"] != null && int(req.headers["x-retry-after"]) > 30`, zeroCtx, false},
		{`req.method == "GET" || (req.size > 0 && (req.latency_ms / req.size) < 10)`, zeroCtx, true},
		{`req.method == "GET" || semver_gte(header("x-api-version"), "2.0.0")`, zeroCtx, true},
		{`false && (10 / 0 == 1)`, zeroCtx, false},
		{`true || (10 / 0 == 1)`, zeroCtx, true},
		{
			`req.size > 0 && (req.latency_ms / req.size) > 5`,
			&RequestContext{Size: 10, LatencyMs: 100},
			true,
		},
		{
			`has_header("x-api-version") && semver_gte(header("x-api-version"), "2.0.0")`,
			&RequestContext{Headers: map[string]string{"x-api-version": "2.3.0"}},
			true,
		},
		{
			`has_header("x-api-version") && semver_gte(header("x-api-version"), "2.0.0")`,
			&RequestContext{Headers: map[string]string{"x-api-version": "1.9.9"}},
			false,
		},
	}

	for _, tc := range cases {
		val, err := eval.EvalString(tc.expr, tc.ctx)
		if err != nil {
			t.Fatalf("expr %q returned unexpected error: %v", tc.expr, err)
		}
		if val.Kind != KindBool || val.BoolVal != tc.want {
			t.Fatalf("expr %q = %v want %v", tc.expr, val, tc.want)
		}
	}

	// Verify PolicyEngine end-to-end with guarded rules.
	engine, err := CompileRules([]Rule{
		{
			ID:         "slow-ratio-limit",
			Priority:   100,
			Expression: `req.size > 0 && (req.latency_ms / req.size) > 20`,
			Action:     ActionRateLimit,
			QuotaPerMin: 30,
			Enabled:    true,
		},
		{
			ID:         "modern-api-route",
			Priority:   50,
			Expression: `has_header("x-api-version") && semver_gte(header("x-api-version"), "2.0.0")`,
			Action:     ActionRoute,
			Target:     "v2-pool",
			Enabled:    true,
		},
	})
	if err != nil {
		t.Fatalf("CompileRules failed: %v", err)
	}
	dec, err := engine.Evaluate(zeroCtx)
	if err != nil {
		t.Fatalf("PolicyEngine.Evaluate failed on zero-size/no-version request: %v", err)
	}
	if dec.Action != ActionAllow {
		t.Fatalf("got action %s want ALLOW", dec.Action)
	}
}

func TestOracleContractBug3NonShortCircuitErrorAndTypeChecks(t *testing.T) {
	eval := NewEvaluator()
	ctx := &RequestContext{Method: "POST", Size: 0, LatencyMs: 50}

	// When LHS is true for &&, RHS MUST be evaluated and surface ErrDivisionByZero.
	if _, err := eval.EvalString(`req.method == "POST" && (req.latency_ms / req.size) > 1`, ctx); !errors.Is(err, ErrDivisionByZero) {
		t.Fatalf("expected ErrDivisionByZero when && does not short-circuit, got %v", err)
	}
	// When LHS is false for ||, RHS MUST be evaluated and surface ErrDivisionByZero.
	if _, err := eval.EvalString(`req.method == "GET" || (req.latency_ms / req.size) > 1`, ctx); !errors.Is(err, ErrDivisionByZero) {
		t.Fatalf("expected ErrDivisionByZero when || does not short-circuit, got %v", err)
	}
	// Non-boolean LHS must fail with ErrTypeMismatch even if it looks falsy/truthy.
	if _, err := eval.EvalString(`123 && false`, ctx); !errors.Is(err, ErrTypeMismatch) {
		t.Fatalf("expected ErrTypeMismatch for non-bool LHS of &&, got %v", err)
	}
	if _, err := eval.EvalString(`"yes" || true`, ctx); !errors.Is(err, ErrTypeMismatch) {
		t.Fatalf("expected ErrTypeMismatch for non-bool LHS of ||, got %v", err)
	}
	// Non-boolean RHS must fail when not short-circuited.
	if _, err := eval.EvalString(`true && 123`, ctx); !errors.Is(err, ErrTypeMismatch) {
		t.Fatalf("expected ErrTypeMismatch for non-bool RHS of &&, got %v", err)
	}
	if _, err := eval.EvalString(`false || "nope"`, ctx); !errors.Is(err, ErrTypeMismatch) {
		t.Fatalf("expected ErrTypeMismatch for non-bool RHS of ||, got %v", err)
	}
}
"""


def _run(cmd: list[str], cwd: Path, timeout: int = 90) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)


def _changed_files(workspace: Path) -> tuple[list[str], list[str]]:
    proc = _run(["git", "status", "--porcelain"], cwd=workspace, timeout=30)
    if proc.returncode != 0:
        return [], [f"git status failed: {proc.stderr.strip()}"]
    changed: list[str] = []
    for line in proc.stdout.splitlines():
        if not line.strip():
            continue
        path_part = line[3:].strip()
        if " -> " in path_part:
            path_part = path_part.split(" -> ", 1)[1].strip()
        changed.append(path_part)
    return changed, []


def _matches_allowed(path: str) -> bool:
    return any(fnmatch.fnmatch(path, pat) for pat in ALLOWED_GLOBS)


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    compiler_ok = False
    tests_passed = 0
    tests_total = 0

    changed, git_errs = _changed_files(workspace)
    errors.extend(git_errs)

    disallowed = [p for p in changed if not _matches_allowed(p)]
    if disallowed:
        errors.append(f"disallowed changed/untracked files outside allowed globs: {disallowed}")

    has_test_edit = any(p.endswith("_test.go") for p in changed)
    if not has_test_edit:
        errors.append("no *_test.go file was added or updated with regression tests")

    # 1. go vet in workspace
    vet = _run(["go", "vet", "./..."], cwd=workspace)
    if vet.returncode != 0:
        errors.append(f"go vet failed: {(vet.stderr or vet.stdout).strip()}")

    # 2. go test -v ./... in workspace
    ws_test = _run(["go", "test", "-v", "./..."], cwd=workspace)
    compiler_ok = vet.returncode == 0 and (
        ws_test.returncode == 0 or "build failed" not in (ws_test.stderr + ws_test.stdout)
    )
    ws_pass_names = re.findall(r"^--- PASS: (\S+)", ws_test.stdout, re.M)
    ws_fail_names = re.findall(r"^--- FAIL: (\S+)", ws_test.stdout, re.M)
    tests_passed += len(ws_pass_names)
    tests_total += len(ws_pass_names) + len(ws_fail_names)
    if ws_test.returncode != 0:
        errors.append(f"workspace go test failed: {(ws_test.stderr or ws_test.stdout).strip()[:1500]}")
    else:
        missing_base = [t for t in BASELINE_TEST_NAMES if t not in set(ws_pass_names)]
        if missing_base:
            errors.append(f"baseline tests missing or not passing: {missing_base}")
        if len(ws_pass_names) <= BASELINE_TESTS:
            errors.append(
                f"expected new regression tests in workspace go test (got {len(ws_pass_names)} passes, baseline is {BASELINE_TESTS})"
            )

    # 3. Hidden contract tests executed in an isolated temp copy (zero workspace pollution)
    with tempfile.TemporaryDirectory(prefix="ho09_oracle_") as tmp:
        tmp_ws = Path(tmp) / "repo"
        shutil.copytree(
            workspace,
            tmp_ws,
            ignore=shutil.ignore_patterns(".git"),
        )
        (tmp_ws / "oracle_contract_test.go").write_text(
            HIDDEN_CONTRACT_TEST_GO, encoding="utf-8"
        )
        ct = _run(["go", "test", "-v", "-run", "^TestOracleContract", "./..."], cwd=tmp_ws)
        ct_pass = re.findall(r"^--- PASS: (\S+)", ct.stdout, re.M)
        ct_fail = re.findall(r"^--- FAIL: (\S+)", ct.stdout, re.M)
        tests_passed += len(ct_pass)
        tests_total += max(len(ct_pass) + len(ct_fail), 6)
        if ct.returncode != 0:
            fail_summary = ", ".join(ct_fail) if ct_fail else "contract test execution error"
            errors.append(
                f"hidden contract tests failed ({fail_summary}): {(ct.stderr or ct.stdout).strip()[:1800]}"
            )

    passed = len(errors) == 0 and compiler_ok
    return {
        "oracle_passed": passed,
        "compiler_ok": compiler_ok,
        "tests_passed": tests_passed,
        "tests_total": max(tests_total, BASELINE_TESTS + 6),
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
