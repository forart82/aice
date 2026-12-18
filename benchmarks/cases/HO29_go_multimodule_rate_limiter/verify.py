#!/usr/bin/env python3
"""Independent verification oracle for HO29_go_multimodule_rate_limiter."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 12
MIN_NEW_TESTS = 4
HIDDEN_TESTS_EXPECTED = 7

HIDDEN_GO_TEST = r'''package broker

import (
	"strings"
	"sync"
	"testing"

	"quotabroker/internal/audit"
	"quotabroker/internal/bucket"
	"quotabroker/internal/policy"
	"quotabroker/internal/window"
)

func TestHidden01PolicyValidationAndOverrideResolution(t *testing.T) {
	if err := (policy.Rule{
		Tenant: "t", Endpoint: "*", Tier: "standard",
		Burst: -1, RefillPerSec: 5, WindowMs: 1000, WindowMax: 10,
	}).Validate(); err == nil {
		t.Fatalf("standard tier negative burst must fail validation")
	}
	if err := (policy.Rule{
		Tenant: "t", Endpoint: "*", Tier: "standard",
		Burst: 5, RefillPerSec: -0.5, WindowMs: 1000, WindowMax: 10,
	}).Validate(); err == nil {
		t.Fatalf("standard tier negative refill must fail validation")
	}
	reg, err := policy.NewRegistry(policy.Rule{
		Tenant: "default", Endpoint: "*", Tier: "free",
		Burst: 1, RefillPerSec: 1, WindowMs: 1000, WindowMax: 1,
	})
	if err != nil {
		t.Fatalf("NewRegistry: %v", err)
	}
	_ = reg.Register(policy.Rule{
		Tenant: "corp", Endpoint: "*", Tier: "standard",
		Burst: 20, RefillPerSec: 10, WindowMs: 1000, WindowMax: 50,
	})
	_ = reg.Register(policy.Rule{
		Tenant: "corp", Endpoint: "/v1/search", Tier: "strict",
		Burst: 2, RefillPerSec: 1, WindowMs: 1000, WindowMax: 3,
	})
	got := reg.Resolve("corp", "/v1/search")
	if got.Tier != "strict" || got.Burst != 2 || got.WindowMax != 3 {
		t.Fatalf("expected exact override, got %+v", got)
	}
	fallback := reg.Resolve("unknown", "/v1/x")
	if fallback.Tier != "free" {
		t.Fatalf("expected fallback default rule, got %+v", fallback)
	}
}

func TestHidden02BucketFractionalRefillCeilRetryAndNoPartialDrain(t *testing.T) {
	b := bucket.New(3, 3.0) // 3 tokens/sec => 333.333... ms per token
	if ok, _ := b.AllowN(1000, 3); !ok {
		t.Fatalf("initial burst consume failed")
	}
	// After 500ms -> 1.5 tokens. Request cost 2 -> deficit 0.5 -> ceil(0.5 * 1000 / 3) = ceil(166.666) = 167ms
	ok, retry := b.AllowN(1500, 2)
	if ok {
		t.Fatalf("expected denial for cost=2 with 1.5 tokens")
	}
	if retry != 167 {
		t.Fatalf("expected ceil retryAfterMs=167, got %d", retry)
	}
	// 1.5 tokens must still be intact -> cost 1 succeeds immediately
	if ok2, _ := b.AllowN(1500, 1); !ok2 {
		t.Fatalf("denied call drained tokens")
	}
	// Full idle restores exact Burst=3.0
	if tok := b.Tokens(10000); tok != 3.0 {
		t.Fatalf("expected tokens capped at Burst=3.0, got %v", tok)
	}
}

func TestHidden03SlidingWindowBoundaryAndConcurrency(t *testing.T) {
	w := window.NewSlidingWindow()
	w.Record("k", 5000, 1000)
	w.Record("k", 5500, 1000)
	if cnt, oldest := w.Count("k", 6000, 1000); cnt != 2 || oldest != 5000 {
		t.Fatalf("inclusive boundary failed: cnt=%d oldest=%d", cnt, oldest)
	}
	if cnt, oldest := w.Count("k", 6001, 1000); cnt != 1 || oldest != 5500 {
		t.Fatalf("post-boundary prune failed: cnt=%d oldest=%d", cnt, oldest)
	}

	var wg sync.WaitGroup
	for g := 0; g < 12; g++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for i := 0; i < 50; i++ {
				ts := int64(7000 + i*5 + id)
				w.Record("race-key", ts, 500)
				w.Count("race-key", ts, 500)
				w.Prune("race-key", ts+600, 500)
			}
		}(g)
	}
	wg.Wait()
}

func TestHidden04BrokerBucketDenialDoesNotConsumeWindowQuota(t *testing.T) {
	reg, err := policy.NewRegistry(policy.Rule{
		Tenant: "default", Endpoint: "*", Tier: "standard",
		Burst: 2, RefillPerSec: 1.0, WindowMs: 5000, WindowMax: 2,
	})
	if err != nil {
		t.Fatalf("NewRegistry: %v", err)
	}
	brk := New(reg)
	// Request 1 uses burst=2 -> allowed, windowCount=1
	if d := brk.Evaluate(Request{Tenant: "u", Endpoint: "/x", Cost: 2, NowMs: 1000}); !d.Allowed || d.WindowCount != 1 {
		t.Fatalf("req1 unexpected: %+v", d)
	}
	// Spam 5 denied bucket requests at t=1000 -> windowCount must remain 1
	for i := 0; i < 5; i++ {
		d := brk.Evaluate(Request{Tenant: "u", Endpoint: "/x", Cost: 1, NowMs: 1000})
		if d.Allowed || d.Reason != "token_bucket_exhausted" || d.WindowCount != 1 || d.RetryAfterMs != 1000 {
			t.Fatalf("denied req %d unexpected: %+v", i, d)
		}
	}
	// At t=2000 (1 token refilled), window still has room (1 < 2) -> allowed!
	if d := brk.Evaluate(Request{Tenant: "u", Endpoint: "/x", Cost: 1, NowMs: 2000}); !d.Allowed || d.WindowCount != 2 {
		t.Fatalf("req after refill should succeed (window not polluted): %+v", d)
	}
}

func TestHidden05BrokerConcurrentEvaluateRaceFree(t *testing.T) {
	reg, _ := policy.NewRegistry(policy.Rule{
		Tenant: "default", Endpoint: "*", Tier: "standard",
		Burst: 50, RefillPerSec: 100, WindowMs: 1000, WindowMax: 100,
	})
	brk := New(reg)
	var wg sync.WaitGroup
	for g := 0; g < 10; g++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for i := 0; i < 30; i++ {
				brk.Evaluate(Request{
					Tenant:   "tenant-concurrent",
					Endpoint: "/v1/data",
					Cost:     1,
					NowMs:    int64(1000 + i*10 + id),
				})
			}
		}(g)
	}
	wg.Wait()
	snap := brk.SnapshotStats()
	st := snap["tenant-concurrent"]
	if st.AllowedCount+st.DeniedCount != 300 {
		t.Fatalf("expected 300 total evaluations, got %+v", st)
	}
}

func TestHidden06BrokerWindowDenialDoesNotConsumeBucketTokens(t *testing.T) {
	reg, _ := policy.NewRegistry(policy.Rule{
		Tenant: "default", Endpoint: "*", Tier: "standard",
		Burst: 10, RefillPerSec: 1.0, WindowMs: 1000, WindowMax: 1,
	})
	brk := New(reg)
	// First req takes 1 token and fills window (1/1)
	if d := brk.Evaluate(Request{Tenant: "w", Endpoint: "/p", Cost: 1, NowMs: 1000}); !d.Allowed {
		t.Fatalf("first req should be allowed: %+v", d)
	}
	// Second req denied by window (not bucket), retryAfterMs = 1000+1000-1200+1 = 801
	d2 := brk.Evaluate(Request{Tenant: "w", Endpoint: "/p", Cost: 5, NowMs: 1200})
	if d2.Allowed || d2.Reason != "window_limit_exceeded" || d2.RetryAfterMs != 801 {
		t.Fatalf("expected window_limit_exceeded retry=801, got %+v", d2)
	}
	// After window expires at t=2001, bucket still has >= 9 tokens -> cost=9 succeeds
	if d3 := brk.Evaluate(Request{Tenant: "w", Endpoint: "/p", Cost: 9, NowMs: 2001}); !d3.Allowed {
		t.Fatalf("window-denied request should not have consumed bucket tokens: %+v", d3)
	}
}

func TestHidden07AuditCSVOrderingAndDenyRateAccuracy(t *testing.T) {
	stats := map[string]audit.TenantStats{
		"charlie": {TenantID: "charlie", AllowedCount: 1, DeniedCount: 2},
		"alpha":   {TenantID: "alpha", AllowedCount: 10, DeniedCount: 0},
		"bravo":   {TenantID: "bravo", AllowedCount: 2, DeniedCount: 1},
	}
	csv := audit.FormatSummaryCSV(stats)
	lines := strings.Split(strings.TrimSpace(csv), "\n")
	want := []string{
		"tenant_id,allowed_count,denied_count,deny_rate_bps",
		"alpha,10,0,0",
		"bravo,2,1,3333",
		"charlie,1,2,6667",
	}
	if len(lines) != len(want) {
		t.Fatalf("line count mismatch: got %d (%q)", len(lines), csv)
	}
	for i := range want {
		if lines[i] != want[i] {
			t.Fatalf("line %d mismatch: got %q, want %q", i, lines[i], want[i])
		}
	}
}
'''


def _count_go_test_funcs(workspace: Path) -> int:
    total = 0
    for gf in (workspace / "internal").rglob("*_test.go"):
        txt = gf.read_text(encoding="utf-8", errors="replace")
        total += len(re.findall(r"^\s*func\s+Test[A-Za-z0-9_]+\s*\(", txt, re.M))
    return total


def _parse_go_test_counts(output: str) -> tuple[int, int]:
    passed = len(re.findall(r"^---\s+PASS:\s+Test", output, re.M))
    failed = len(re.findall(r"^---\s+FAIL:\s+Test", output, re.M))
    return passed, failed


def _run_go_vet(sandbox: Path) -> tuple[bool, int, list[str]]:
    proc = subprocess.run(
        ["go", "vet", "./..."],
        cwd=sandbox,
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    combined = f"{proc.stdout}\n{proc.stderr}"
    diag = [ln.strip() for ln in combined.splitlines() if ".go:" in ln]
    warns = len(diag) + (1 if proc.returncode != 0 and not diag else 0)
    return (proc.returncode == 0 and warns == 0), warns, diag[:5]


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    total_go_tests = _count_go_test_funcs(workspace)
    new_tests_added = max(0, total_go_tests - BASELINE_VISIBLE_TESTS)

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho29_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents"))

        build_proc = subprocess.run(
            ["go", "build", "./..."],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=90,
            check=False,
        )
        compiler_ok = build_proc.returncode == 0
        if not compiler_ok:
            errors.append(f"go build failed: {(build_proc.stderr or build_proc.stdout).strip()[:300]}")

        lint_ok, lint_warnings, lint_errs = _run_go_vet(sandbox)
        if not lint_ok:
            errors.extend(lint_errs or [f"go vet reported {lint_warnings} warning(s)"])

        vis_passed = 0
        vis_total = 0
        vis_ok = False
        if compiler_ok:
            vis_proc = subprocess.run(
                ["go", "test", "-race", "-v", "./..."],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=120,
                check=False,
            )
            vis_out = f"{vis_proc.stdout}\n{vis_proc.stderr}"
            vp, vf = _parse_go_test_counts(vis_out)
            vis_passed = vp
            vis_total = vp + vf
            vis_ok = (
                vis_proc.returncode == 0
                and vf == 0
                and vp >= BASELINE_VISIBLE_TESTS
            )
            if not vis_ok:
                errors.append(
                    f"Visible go test -race failed ({vp}/{vis_total}, baseline >= {BASELINE_VISIBLE_TESTS}): "
                    f"{vis_out.strip()[-300:]}"
                )

        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added Go tests, found {new_tests_added}")

        hid_path = sandbox / "internal" / "broker" / "oracle_hidden_test.go"
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        if compiler_ok:
            try:
                hid_path.write_text(HIDDEN_GO_TEST.lstrip("\n"), encoding="utf-8")
                hid_proc = subprocess.run(
                    ["go", "test", "-race", "-v", "-run", "^TestHidden", "./internal/broker"],
                    cwd=sandbox,
                    capture_output=True,
                    text=True,
                    timeout=120,
                    check=False,
                )
                hid_out = f"{hid_proc.stdout}\n{hid_proc.stderr}"
                hp, hf = _parse_go_test_counts(hid_out)
                if hp + hf > 0:
                    hid_total = hp + hf
                hid_passed = hp
                hid_ok = hid_proc.returncode == 0 and hf == 0 and hp >= HIDDEN_TESTS_EXPECTED
                if not hid_ok:
                    errors.append(
                        f"Hidden go test -race failed ({hp}/{hid_total}): {hid_out.strip()[-300:]}"
                    )
            finally:
                hid_path.unlink(missing_ok=True)

    passed = compiler_ok and vis_ok and hid_ok and lint_ok and new_tests_added >= MIN_NEW_TESTS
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
