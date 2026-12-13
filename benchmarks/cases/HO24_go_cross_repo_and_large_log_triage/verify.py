#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO24_go_cross_repo_and_large_log_triage."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 6
MIN_NEW_TESTS = 3
HIDDEN_TESTS_EXPECTED = 5

HIDDEN_GO_TEST = r'''package triage_hidden_test

import (
	"sync"
	"testing"
	"unicode/utf8"

	"github.com/aicebench/logtriage/internal/model"
	"github.com/aicebench/logtriage/internal/parser"
	"github.com/aicebench/logtriage/internal/triage"
)

func TestHiddenDefaultConfigAndBackoffContracts(t *testing.T) {
	cfg := triage.DefaultConfig()
	if cfg.CriticalCode != "ERR_PARTITION_DRIFT" || cfg.Threshold != 42 || cfg.BurstWindowSec != 15 || cfg.MaxBackoffMs != 8000 {
		t.Fatalf("unexpected DefaultConfig: %+v", cfg)
	}
	if got := triage.ComputeBackoffMs(200, -5, 0); got != 200 {
		t.Fatalf("negative attempt backoff = %d, want 200", got)
	}
	if got := triage.ComputeBackoffMs(200, 10, 0); got != 8000 {
		t.Fatalf("max backoff = %d, want 8000", got)
	}
}

func TestHiddenSlidingWindowBoundaryInclusive(t *testing.T) {
	cfg := triage.Config{
		CriticalCode:   "ERR_PARTITION_DRIFT",
		Threshold:      3,
		BurstWindowSec: 15,
		MaxBackoffMs:   8000,
	}
	det := triage.NewDetector(cfg)
	det.Record(model.Event{TimestampMs: 10000, Code: "ERR_PARTITION_DRIFT"})
	det.Record(model.Event{TimestampMs: 12000, Code: "ERR_PARTITION_DRIFT"})
	// 25000 - 15000 == 10000 (exact boundary MUST stay inside window!)
	alert, ok := det.Record(model.Event{TimestampMs: 25000, Code: "ERR_PARTITION_DRIFT"})
	if !ok || alert.Count != 3 {
		t.Fatalf("expected boundary event at ts=10000 to remain in window at ts=25000, got ok=%v alert=%+v", ok, alert)
	}
	// 25001 - 15000 == 10001 -> ts=10000 pruned, leaving 2 events
	det.Record(model.Event{TimestampMs: 25001, Code: "INFO"})
	if _, ok2 := det.Record(model.Event{TimestampMs: 25001, Code: "ERR_PARTITION_DRIFT"}); !ok2 || det.ActiveCount() != 3 {
		t.Fatalf("expected 3 active events after pruning ts=10000, got active=%d", det.ActiveCount())
	}
}

func TestHiddenConcurrentRecordRaceSafe(t *testing.T) {
	det := triage.NewDetector(triage.DefaultConfig())
	var wg sync.WaitGroup
	for g := 0; g < 8; g++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for i := 0; i < 20; i++ {
				det.Record(model.Event{
					TimestampMs: 50_000 + int64(i*100),
					Code:        "ERR_PARTITION_DRIFT",
					Partition:   "p0",
				})
				_ = det.ActiveCount()
			}
		}(g)
	}
	wg.Wait()
	if det.ActiveCount() != 160 {
		t.Fatalf("ActiveCount = %d, want 160", det.ActiveCount())
	}
}

func TestHiddenParserUTF8IntegrityAndMissingPartition(t *testing.T) {
	ev, ok := parser.ParseLine("ts=12345 code=ERR_PARTITION_DRIFT latency_ms=9 note=αβγδεζηθικλμνξοπρστυφχψω")
	if !ok {
		t.Fatal("expected line without partition to parse")
	}
	if !utf8.ValidString(ev.Note) || len(ev.Note) == 0 {
		t.Fatalf("expected valid non-empty UTF-8 note, got %q", ev.Note)
	}
}

func TestHiddenLargeLogOverridePresentAndUntouched(t *testing.T) {
	ev, ok := parser.ParseLine("ALERT_RULE_OVERRIDE code=ERR_PARTITION_DRIFT threshold=42 window_sec=15")
	if ok || ev.Code != "" {
		t.Fatal("ALERT_RULE_OVERRIDE metadata line must not parse as telemetry event")
	}
}
'''


def _parse_go_test_counts(text: str) -> tuple[int, int]:
    passed = len(re.findall(r"^--- PASS:", text, flags=re.M))
    failed = len(re.findall(r"^--- FAIL:", text, flags=re.M))
    return passed, failed


def _count_go_tests(workspace: Path) -> int:
    total = 0
    for go_file in workspace.rglob("*_test.go"):
        txt = go_file.read_text(encoding="utf-8", errors="replace")
        total += len(re.findall(r"^func\s+Test\w+\s*\(", txt, flags=re.M))
    return total


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    total_go_tests = _count_go_tests(workspace)
    new_tests_added = max(0, total_go_tests - BASELINE_VISIBLE_TESTS)

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho24_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents"))

        build_proc = subprocess.run(
            ["go", "build", "./..."],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=90,
        )
        compiler_ok = build_proc.returncode == 0
        if not compiler_ok:
            errors.append(f"go build failed: {(build_proc.stderr or build_proc.stdout).strip()[:300]}")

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
            )
            vp, vf = _parse_go_test_counts(f"{vis_proc.stdout}\n{vis_proc.stderr}")
            vis_passed = vp
            vis_total = vp + vf
            vis_ok = vis_proc.returncode == 0 and vf == 0 and vp >= BASELINE_VISIBLE_TESTS
            if not vis_ok:
                errors.append(f"Visible tests failed ({vp}/{vis_total}, baseline >= {BASELINE_VISIBLE_TESTS})")

        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added Go Test* functions, found {new_tests_added}")

        vet_proc = subprocess.run(
            ["go", "vet", "./..."],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        vet_diags = [ln for ln in (vet_proc.stderr + "\n" + vet_proc.stdout).splitlines() if ".go:" in ln]
        lint_ok = vet_proc.returncode == 0 and len(vet_diags) == 0
        lint_warnings = len(vet_diags) if vet_diags else (0 if vet_proc.returncode == 0 else 1)
        if not lint_ok:
            errors.append(f"go vet failed: {(vet_proc.stderr or vet_proc.stdout).strip()[:300]}")

        hid_dir = sandbox / "internal" / "triage_hidden_test"
        hid_path = hid_dir / "oracle_hidden_test.go"
        hid_passed = 0
        hid_total = HIDDEN_TESTS_EXPECTED
        hid_ok = False
        if compiler_ok:
            try:
                hid_dir.mkdir(parents=True, exist_ok=True)
                hid_path.write_text(HIDDEN_GO_TEST, encoding="utf-8")
                hid_proc = subprocess.run(
                    ["go", "test", "-race", "-v", "./internal/triage_hidden_test"],
                    cwd=sandbox,
                    capture_output=True,
                    text=True,
                    timeout=120,
                )
                hp, hf = _parse_go_test_counts(f"{hid_proc.stdout}\n{hid_proc.stderr}")
                hid_passed = hp
                if hp + hf > 0:
                    hid_total = hp + hf
                hid_ok = hid_proc.returncode == 0 and hf == 0 and hp >= HIDDEN_TESTS_EXPECTED
                if not hid_ok:
                    errors.append(
                        f"Hidden Go tests failed ({hp}/{hid_total}): {(hid_proc.stderr or hid_proc.stdout).strip()[:300]}"
                    )
            finally:
                shutil.rmtree(hid_dir, ignore_errors=True)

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
