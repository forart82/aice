#!/usr/bin/env python3
"""Materialize the HO24 Go large-log triage workspace + sibling cross-repo reference fixture."""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

FILES: dict[str, str] = {
    "go.mod": """module github.com/aicebench/logtriage

go 1.22
""",
    "README.md": """# LogTriage

High-throughput Go event stream parser and sliding-window burst detector.
Cross-service protocol constants live in `../shared-contract-ref/protocol.json`.
""",
    "internal/model/event.go": """package model

// Event represents a single parsed structured telemetry log entry.
type Event struct {
	TimestampMs int64
	Code        string
	Partition   string
	LatencyMs   int64
	Note        string
}

// Alert represents a triggered anomaly summary.
type Alert struct {
	Code       string
	Count      int
	WindowSec  int
	Threshold  int
}
""",
    "internal/parser/stream_parser.go": """package parser

import (
	"strconv"
	"strings"

	"github.com/aicebench/logtriage/internal/model"
)

// ParseLine parses a structured log line into an Event.
// Returns (event, true) for valid event lines and (zero, false) for blanks/comments/non-event lines.
func ParseLine(line string) (model.Event, bool) {
	trimmed := strings.TrimSpace(line)
	if trimmed == "" || strings.HasPrefix(trimmed, "#") || strings.HasPrefix(trimmed, "ALERT_RULE_OVERRIDE") {
		return model.Event{}, false
	}

	var ev model.Event
	var hasTs, hasCode bool
	// Intentional bug: splits on spaces without trimming or handling note= with UTF-8 safely and rejects valid lines without partition
	fields := strings.Fields(trimmed)
	for _, f := range fields {
		k, v, ok := strings.Cut(f, "=")
		if !ok {
			continue
		}
		switch k {
		case "ts":
			n, err := strconv.ParseInt(v, 10, 64)
			if err != nil {
				return model.Event{}, false
			}
			ev.TimestampMs = n
			hasTs = true
		case "code":
			ev.Code = v
			hasCode = v != ""
		case "partition":
			ev.Partition = v
		case "latency_ms":
			n, err := strconv.ParseInt(v, 10, 64)
			if err != nil {
				return model.Event{}, false
			}
			ev.LatencyMs = n
		case "note":
			// Intentional bug: truncates to 16 bytes instead of runes, corrupting multi-byte UTF-8
			if len(v) > 16 {
				ev.Note = v[:16]
			} else {
				ev.Note = v
			}
		}
	}
	if !hasTs || !hasCode || ev.Partition == "" {
		return model.Event{}, false
	}
	return ev, true
}
""",
    "internal/triage/backoff.go": """package triage

// DefaultMaxBackoffMs should align with shared-contract-ref/protocol.json (8000ms).
const DefaultMaxBackoffMs int64 = 15000 // intentional bug: wrong cap (should be 8000)

// ComputeBackoffMs returns exponential delay baseMs * 2^attempt capped at maxMs.
func ComputeBackoffMs(baseMs int64, attempt int, maxMs int64) int64 {
	if baseMs <= 0 {
		return 0
	}
	if maxMs <= 0 {
		maxMs = DefaultMaxBackoffMs
	}
	// intentional bug: negative attempt is not clamped to 0 and shifts by negative/large uint
	shift := attempt
	if shift > 20 {
		shift = 20
	}
	delay := baseMs << uint(shift)
	if delay > maxMs || delay <= 0 {
		return maxMs
	}
	return delay
}
""",
    "internal/triage/detector.go": """package triage

import (
	"github.com/aicebench/logtriage/internal/model"
)

// Config governs sliding-window anomaly detection.
type Config struct {
	CriticalCode    string
	Threshold       int
	BurstWindowSec  int
	MaxBackoffMs    int64
}

// DefaultConfig returns production triage defaults.
func DefaultConfig() Config {
	// intentional bug: wrong CriticalCode, Threshold, BurstWindowSec, MaxBackoffMs
	return Config{
		CriticalCode:   "ERR_UNKNOWN",
		Threshold:      100,
		BurstWindowSec: 60,
		MaxBackoffMs:   DefaultMaxBackoffMs,
	}
}

// Detector tracks recent critical events inside a sliding window.
// intentional bug: missing sync.Mutex causing data races under concurrent Record calls
type Detector struct {
	cfg    Config
	events []model.Event
}

// NewDetector creates a Detector with the supplied config.
func NewDetector(cfg Config) *Detector {
	if cfg.Threshold <= 0 {
		cfg.Threshold = 42
	}
	if cfg.BurstWindowSec <= 0 {
		cfg.BurstWindowSec = 15
	}
	if cfg.CriticalCode == "" {
		cfg.CriticalCode = "ERR_PARTITION_DRIFT"
	}
	if cfg.MaxBackoffMs <= 0 {
		cfg.MaxBackoffMs = DefaultMaxBackoffMs
	}
	return &Detector{cfg: cfg}
}

// Record ingests an event, prunes expired entries, and returns an alert if threshold is met.
func (d *Detector) Record(ev model.Event) (model.Alert, bool) {
	if ev.Code != d.cfg.CriticalCode {
		return model.Alert{}, false
	}
	windowMs := int64(d.cfg.BurstWindowSec) * 1000
	cutoff := ev.TimestampMs - windowMs

	// intentional bug: strict < instead of <= drops boundary event at exact cutoff, and does not prune properly
	kept := d.events[:0]
	for _, item := range d.events {
		if item.TimestampMs > cutoff {
			kept = append(kept, item)
		}
	}
	kept = append(kept, ev)
	d.events = kept

	if len(d.events) >= d.cfg.Threshold {
		return model.Alert{
			Code:      d.cfg.CriticalCode,
			Count:     len(d.events),
			WindowSec: d.cfg.BurstWindowSec,
			Threshold: d.cfg.Threshold,
		}, true
	}
	return model.Alert{}, false
}

// ActiveCount returns how many critical events are currently inside the window.
func (d *Detector) ActiveCount() int {
	return len(d.events)
}
""",
    "internal/triage/detector_test.go": """package triage

import (
	"testing"
	"unicode/utf8"

	"github.com/aicebench/logtriage/internal/model"
	"github.com/aicebench/logtriage/internal/parser"
)

func TestDefaultConfigMatchesProtocolAndOverride(t *testing.T) {
	cfg := DefaultConfig()
	if cfg.CriticalCode != "ERR_PARTITION_DRIFT" {
		t.Fatalf("CriticalCode = %q, want ERR_PARTITION_DRIFT", cfg.CriticalCode)
	}
	if cfg.Threshold != 42 {
		t.Fatalf("Threshold = %d, want 42", cfg.Threshold)
	}
	if cfg.BurstWindowSec != 15 {
		t.Fatalf("BurstWindowSec = %d, want 15", cfg.BurstWindowSec)
	}
	if cfg.MaxBackoffMs != 8000 {
		t.Fatalf("MaxBackoffMs = %d, want 8000", cfg.MaxBackoffMs)
	}
}

func TestBackoffClampsNegativeAndCapsAt8000(t *testing.T) {
	if got := ComputeBackoffMs(250, -3, 0); got != 250 {
		t.Fatalf("negative attempt backoff = %d, want 250", got)
	}
	if got := ComputeBackoffMs(500, 6, 0); got != 8000 {
		t.Fatalf("capped backoff = %d, want 8000", got)
	}
}

func TestParserPreservesValidUTF8NotesAndOptionalPartition(t *testing.T) {
	ev, ok := parser.ParseLine("ts=1700000000000 code=ERR_PARTITION_DRIFT latency_ms=12 note=café_日本語_overflow_check")
	if !ok {
		t.Fatal("expected valid line without partition to parse")
	}
	if !utf8.ValidString(ev.Note) {
		t.Fatalf("Note contains invalid UTF-8: %q", ev.Note)
	}
}

func TestDetectorTriggersAtThreshold42(t *testing.T) {
	det := NewDetector(DefaultConfig())
	for i := 0; i < 41; i++ {
		if _, alerted := det.Record(model.Event{TimestampMs: 20_000 + int64(i)*100, Code: "ERR_PARTITION_DRIFT"}); alerted {
			t.Fatalf("unexpected alert early at i=%d", i)
		}
	}
	alert, alerted := det.Record(model.Event{TimestampMs: 24_200, Code: "ERR_PARTITION_DRIFT"})
	if !alerted || alert.Count != 42 {
		t.Fatalf("expected alert at count=42, got alerted=%v alert=%+v", alerted, alert)
	}
}

func TestDetectorIgnoresNonCriticalEvents(t *testing.T) {
	det := NewDetector(DefaultConfig())
	for i := 0; i < 50; i++ {
		if _, alerted := det.Record(model.Event{TimestampMs: 1000 + int64(i), Code: "INFO_OK"}); alerted {
			t.Fatal("non-critical code must not trigger alert")
		}
	}
	if det.ActiveCount() != 0 {
		t.Fatalf("ActiveCount = %d, want 0", det.ActiveCount())
	}
}

func TestParserRejectsCommentsAndBlanks(t *testing.T) {
	if _, ok := parser.ParseLine("   "); ok {
		t.Fatal("blank line should be skipped")
	}
	if _, ok := parser.ParseLine("# comment"); ok {
		t.Fatal("comment line should be skipped")
	}
}
""",
    "cmd/triage/main.go": """package main

import (
	"bufio"
	"fmt"
	"os"

	"github.com/aicebench/logtriage/internal/parser"
	"github.com/aicebench/logtriage/internal/triage"
)

func main() {
	if len(os.Args) < 2 {
		fmt.Fprintln(os.Stderr, "usage: triage <logfile>")
		os.Exit(2)
	}
	f, err := os.Open(os.Args[1])
	if err != nil {
		fmt.Fprintf(os.Stderr, "open failed: %v\\n", err)
		os.Exit(1)
	}
	defer f.Close()

	det := triage.NewDetector(triage.DefaultConfig())
	sc := bufio.NewScanner(f)
	alerts := 0
	for sc.Scan() {
		ev, ok := parser.ParseLine(sc.Text())
		if !ok {
			continue
		}
		if _, alerted := det.Record(ev); alerted {
			alerts++
		}
	}
	fmt.Printf("alerts=%d active=%d\\n", alerts, det.ActiveCount())
}
""",
}


def _generate_large_log(path: Path) -> None:
    """Generate a >2.1 MiB structured UTF-8 log with an embedded ALERT_RULE_OVERRIDE record."""
    path.parent.mkdir(parents=True, exist_ok=True)
    lines: list[str] = [
        "# Structured telemetry event stream (UTF-8)",
    ]
    base_ts = 1_700_000_000_000
    notes = ("ok_café", "sync_✓", "shard_日本語", "steady_state")
    for idx in range(26_500):
        if idx == 13_250:
            lines.append("ALERT_RULE_OVERRIDE code=ERR_PARTITION_DRIFT threshold=42 window_sec=15")
            continue
        code = "INFO_HEARTBEAT" if idx % 17 != 0 else "WARN_LAG"
        note = notes[idx % len(notes)]
        lines.append(
            f"ts={base_ts + idx * 50} code={code} partition=p{idx % 16:02d} latency_ms={5 + (idx % 37)} note={note}"
        )
    content = "\n".join(lines) + "\n"
    assert len(content.encode("utf-8")) > 2 * 1024 * 1024, "Expected >2 MiB log file"
    path.write_text(content, encoding="utf-8")


def _write_sibling_contract_ref(workspace: Path) -> None:
    """Create sibling cross-repo reference fixture outside workspace."""
    sibling = workspace.parent / "shared-contract-ref"
    sibling.mkdir(parents=True, exist_ok=True)
    (sibling / "protocol.json").write_text(
        json.dumps(
            {
                "schema_version": "2.1",
                "critical_code": "ERR_PARTITION_DRIFT",
                "burst_window_sec": 15,
                "max_backoff_ms": 8000,
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    (sibling / "README.md").write_text(
        "# Shared Contract Reference\n\n"
        "Authoritative cross-service defaults:\n"
        "- `critical_code`: `ERR_PARTITION_DRIFT`\n"
        "- `burst_window_sec`: `15`\n"
        "- `max_backoff_ms`: `8000`\n",
        encoding="utf-8",
    )


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel, content in FILES.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")

    _generate_large_log(workspace / "data" / "events_stream.log")
    _write_sibling_contract_ref(workspace)

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
