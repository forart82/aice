#!/usr/bin/env python3
"""Independent v2.0 quality-hardened oracle for HO14 (Go protocol, lease, race & vet)."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_TEST_NAMES = {
    "TestFrameRoundtripAndCRC",
    "TestSessionDrainingRejectsPublishAllowsAckAndHeartbeat",
    "TestSessionRecordAckIdempotentAndContiguous",
    "TestSessionConcurrentStateAndStatsRace",
    "TestLeaseExpiryBoundaryAndMonotonicTokens",
    "TestLeaseRenewEnforcesOwnerAndExpiry",
    "TestLeaseConcurrentValidateAndAcquireRace",
    "TestRegistryFormatSummary",
    "TestRegistryConcurrentIncAndSnapshotRace",
    "TestMatchTopicWildcards",
    "TestBrokerLeaseGatedPublishAndPayloadIsolation",
    "TestBrokerCloseSessionCleansUpSubscriptions",
    "TestBrokerConcurrentPublishSubscribeCloseRace",
}
BASELINE_VISIBLE_TESTS = len(BASELINE_TEST_NAMES)
MIN_NEW_TESTS = 3
EXPECTED_HIDDEN_TESTS = 6

HIDDEN_ORACLE_GO = r"""package broker_test

import (
	"bytes"
	"errors"
	"fmt"
	"sync"
	"testing"
	"time"

	"example.com/fluxbroker/pkg/broker"
	"example.com/fluxbroker/pkg/lease"
	"example.com/fluxbroker/pkg/protocol"
)

type oracleClock struct {
	mu  sync.Mutex
	now time.Time
}

func (c *oracleClock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.now
}

func (c *oracleClock) Advance(d time.Duration) {
	c.mu.Lock()
	c.now = c.now.Add(d)
	c.mu.Unlock()
}

func TestOracleHiddenSessionDrainAndDuplicateAck(t *testing.T) {
	clk := &oracleClock{now: time.Date(2026, 4, 1, 0, 0, 0, 0, time.UTC)}
	sess := protocol.NewSession("oracle-sess", protocol.SessionConfig{MaxInFlight: 4}, clk.Now)

	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FrameHandshake, Seq: 1}); err != nil {
		t.Fatalf("handshake failed: %v", err)
	}
	for i := 1; i <= 4; i++ {
		seq, err := sess.NextSeq()
		if err != nil || seq != uint64(i) {
			t.Fatalf("NextSeq #%d = (%d, %v)", i, seq, err)
		}
	}
	if _, err := sess.NextSeq(); !errors.Is(err, protocol.ErrWindowFull) {
		t.Fatalf("expected ErrWindowFull, got %v", err)
	}

	// Out-of-order ACKs: 4, 2, 3, then 1 closes the entire window contiguously.
	for _, seq := range []uint64{4, 2, 3} {
		changed, err := sess.RecordAck(seq)
		if err != nil || !changed {
			t.Fatalf("RecordAck(%d) = (%v, %v)", seq, changed, err)
		}
	}
	if st := sess.Stats(); st.HighestContiguousAck != 0 || st.PendingCount != 1 {
		t.Fatalf("before seq 1 ack, unexpected stats: %+v", st)
	}
	// Duplicate ACK of already-acked out-of-order seq 3 must be idempotent.
	if changed, err := sess.RecordAck(3); err != nil || changed {
		t.Fatalf("duplicate out-of-order ACK(3) = (%v, %v)", changed, err)
	}

	if err := sess.Transition(protocol.StateDraining); err != nil {
		t.Fatalf("Transition(StateDraining): %v", err)
	}
	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FramePublish, Seq: 10}); !errors.Is(err, protocol.ErrSessionDraining) {
		t.Fatalf("expected ErrSessionDraining during drain, got %v", err)
	}
	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FrameAck, Seq: 1}); err != nil {
		t.Fatalf("ACK(1) during drain failed: %v", err)
	}
	if st := sess.Stats(); st.HighestContiguousAck != 4 || st.PendingCount != 0 || st.FramesRejected < 1 || st.DuplicateAcks != 1 {
		t.Fatalf("unexpected post-drain stats: %+v", st)
	}
	// Duplicate ACK after contiguous advance must also be idempotent.
	if changed, err := sess.RecordAck(1); err != nil || changed {
		t.Fatalf("duplicate contiguous ACK(1) = (%v, %v)", changed, err)
	}
	if _, err := sess.RecordAck(0); !errors.Is(err, protocol.ErrUnknownSequence) {
		t.Fatalf("expected ErrUnknownSequence for 0, got %v", err)
	}

	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FrameClose, Seq: 11}); err != nil {
		t.Fatalf("FrameClose failed: %v", err)
	}
	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FrameClose, Seq: 12}); err != nil {
		t.Fatalf("idempotent FrameClose failed: %v", err)
	}
	if _, err := sess.HandleFrame(protocol.Frame{Type: protocol.FrameHeartbeat, Seq: 13}); !errors.Is(err, protocol.ErrSessionClosed) {
		t.Fatalf("expected ErrSessionClosed after close, got %v", err)
	}
}

func TestOracleHiddenLeaseMonotonicFencingAndBoundary(t *testing.T) {
	clk := &oracleClock{now: time.Date(2026, 4, 2, 0, 0, 0, 0, time.UTC)}
	coord := lease.NewCoordinator(clk.Now)

	l1, err := coord.Acquire("r1", "owner-a", 10*time.Second)
	if err != nil || l1.Token != 1 {
		t.Fatalf("l1 = (%+v, %v)", l1, err)
	}
	l2, err := coord.Acquire("r2", "owner-b", 10*time.Second)
	if err != nil || l2.Token != 2 {
		t.Fatalf("l2 = (%+v, %v)", l2, err)
	}
	// Same owner cannot double-acquire an active resource.
	if _, err := coord.Acquire("r1", "owner-a", 10*time.Second); !errors.Is(err, lease.ErrLeaseHeld) {
		t.Fatalf("expected ErrLeaseHeld for same owner, got %v", err)
	}

	// Release r2 and re-acquire: token must strictly advance to 3.
	if err := coord.Release("r2", "owner-b", l2.Token); err != nil {
		t.Fatalf("Release r2: %v", err)
	}
	l3, err := coord.Acquire("r2", "owner-c", 5*time.Second)
	if err != nil || l3.Token != 3 {
		t.Fatalf("expected token 3 after release, got (%+v, %v)", l3, err)
	}

	// Advance to exact expiry of l3 (t+5s): l3 expired, l1 still active.
	clk.Advance(5 * time.Second)
	if !l3.IsExpired(clk.Now()) || coord.Validate("r2", l3.Token) {
		t.Fatalf("l3 must be expired at exact boundary")
	}
	if _, err := coord.Renew("r2", "owner-c", l3.Token, 5*time.Second); !errors.Is(err, lease.ErrLeaseExpired) {
		t.Fatalf("expected ErrLeaseExpired for expired renew, got %v", err)
	}

	// Renew l1 by wrong owner or wrong token must fail, then valid renew succeeds preserving token.
	if _, err := coord.Renew("r1", "owner-wrong", l1.Token, 10*time.Second); !errors.Is(err, lease.ErrFencingTokenMismatch) {
		t.Fatalf("expected ErrFencingTokenMismatch for wrong owner, got %v", err)
	}
	if _, err := coord.Renew("r1", "owner-a", l1.Token+99, 10*time.Second); !errors.Is(err, lease.ErrFencingTokenMismatch) {
		t.Fatalf("expected ErrFencingTokenMismatch for wrong token, got %v", err)
	}
	l1Renewed, err := coord.Renew("r1", "owner-a", l1.Token, 10*time.Second)
	if err != nil || l1Renewed.Token != l1.Token || !l1Renewed.ExpiresAt.Equal(clk.Now().Add(10*time.Second)) {
		t.Fatalf("unexpected renewed lease: %+v, err=%v", l1Renewed, err)
	}

	// Re-acquire r2 after expiry must get token 4.
	l4, err := coord.Acquire("r2", "owner-d", 10*time.Second)
	if err != nil || l4.Token != 4 {
		t.Fatalf("expected token 4 after expiry re-acquire, got (%+v, %v)", l4, err)
	}
	if coord.HighestToken() != 4 {
		t.Fatalf("expected HighestToken=4, got %d", coord.HighestToken())
	}
}

func TestOracleHiddenTopicWildcardAndPayloadIsolation(t *testing.T) {
	if !broker.MatchTopic("a.b.#", "a.b") || !broker.MatchTopic("a.b.#", "a.b.c.d") {
		t.Fatalf("trailing # matching failed")
	}
	if broker.MatchTopic("a.#.c", "a.b.c") || broker.MatchTopic("", "a") || broker.MatchTopic("a", "") {
		t.Fatalf("invalid pattern or empty topic unexpectedly matched")
	}
	if broker.MatchTopic("a.*", "a") || broker.MatchTopic("a.*", "a.b.c") {
		t.Fatalf("single-segment * matched wrong depth")
	}

	b := broker.NewBroker(broker.Config{Name: "iso"})
	_, _ = b.RegisterSession("pub")
	_, _ = b.RegisterSession("s1")
	_, _ = b.RegisterSession("s2")
	sub1, err := b.Subscribe("s1", "inv.#", 4)
	if err != nil {
		t.Fatalf("sub1: %v", err)
	}
	sub2, err := b.Subscribe("s2", "inv.*", 4)
	if err != nil {
		t.Fatalf("sub2: %v", err)
	}

	buf := []byte("original-data")
	res, err := b.Publish("pub", "inv.update", buf, "", 0)
	if err != nil || res.DeliveredCount != 2 {
		t.Fatalf("Publish = (%+v, %v)", res, err)
	}
	buf[0] = 'Z'

	var m1, m2 broker.Message
	select {
	case m1 = <-sub1.Messages():
	default:
		t.Fatalf("sub1 missing expected message")
	}
	m1.Payload[0] = 'Q'
	select {
	case m2 = <-sub2.Messages():
	default:
		t.Fatalf("sub2 missing expected message")
	}
	if !bytes.Equal(m2.Payload, []byte("original-data")) {
		t.Fatalf("subscriber payload isolation violated: m2 got %q", string(m2.Payload))
	}
}

func TestOracleHiddenLeaseGatedPublishAndSessionCleanup(t *testing.T) {
	clk := &oracleClock{now: time.Date(2026, 4, 3, 0, 0, 0, 0, time.UTC)}
	b := broker.NewBroker(broker.Config{Name: "gate", NowFn: clk.Now})
	_, _ = b.RegisterSession("leader")
	_, _ = b.RegisterSession("reader")
	sub, err := b.Subscribe("reader", "ledger.#", 4)
	if err != nil {
		t.Fatalf("Subscribe: %v", err)
	}

	l1, err := b.Leases().Acquire("ledger-writer", "leader", 10*time.Second)
	if err != nil {
		t.Fatalf("Acquire: %v", err)
	}
	res, err := b.Publish("leader", "ledger", []byte("ok-1"), "ledger-writer", l1.Token)
	if err != nil {
		t.Fatalf("Publish with valid lease failed: %v", err)
	}
	if res.DeliveredCount != 1 {
		t.Fatalf("expected DeliveredCount=1 for ledger.# matching ledger, got %+v", res)
	}
	select {
	case <-sub.Messages():
	default:
		t.Fatalf("expected buffered message on sub")
	}

	// Expire lease at exact boundary -> Publish MUST reject and deliver 0 messages.
	clk.Advance(10 * time.Second)
	if _, err := b.Publish("leader", "ledger", []byte("stale"), "ledger-writer", l1.Token); !errors.Is(err, broker.ErrInvalidLease) {
		t.Fatalf("expected ErrInvalidLease after expiry, got %v", err)
	}
	if b.Metrics().Counter("rejected_lease") != 1 {
		t.Fatalf("expected rejected_lease=1, got %d", b.Metrics().Counter("rejected_lease"))
	}
	select {
	case m := <-sub.Messages():
		t.Fatalf("unexpected delivery after lease rejection: %+v", m)
	default:
	}

	// Drain publisher -> Publish must reject with ErrSessionDraining.
	if err := b.DrainSession("leader"); err != nil {
		t.Fatalf("DrainSession: %v", err)
	}
	if _, err := b.Publish("leader", "ledger", []byte("draining"), "", 0); !errors.Is(err, protocol.ErrSessionDraining) {
		t.Fatalf("expected ErrSessionDraining, got %v", err)
	}

	// Close reader -> subscription closed and removed.
	if err := b.CloseSession("reader"); err != nil {
		t.Fatalf("CloseSession: %v", err)
	}
	if !sub.IsClosed() || b.Stats().Subscriptions != 0 {
		t.Fatalf("subscription not cleaned up on CloseSession: closed=%v subs=%d", sub.IsClosed(), b.Stats().Subscriptions)
	}
}

func TestOracleHiddenHighConcurrencyBrokerStressRace(t *testing.T) {
	b := broker.NewBroker(broker.Config{Name: "oracle-race", AuditCapacity: 32})
	_, _ = b.RegisterSession("pub-0")
	_, _ = b.RegisterSession("pub-1")

	var wg sync.WaitGroup
	for p := 0; p < 6; p++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			pub := fmt.Sprintf("pub-%d", id%2)
			for i := 0; i < 60; i++ {
				payload := []byte(fmt.Sprintf("msg-%d-%d", id, i))
				_, _ = b.Publish(pub, "jobs.run", payload, "", 0)
				_ = b.Stats()
				_ = b.Metrics().Snapshot()
				_ = b.Metrics().FormatSummary()
				recent := b.Audit().Recent(10)
				if len(recent) > 0 {
					recent[0].Detail = "mutated-copy"
				}
			}
		}(p)
	}

	for w := 0; w < 6; w++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			sid := fmt.Sprintf("worker-%d", id)
			for i := 0; i < 15; i++ {
				if _, err := b.RegisterSession(sid); err == nil {
					if sub, err := b.Subscribe(sid, "jobs.#", 4); err == nil {
						for k := 0; k < 2; k++ {
							select {
							case msg, ok := <-sub.Messages():
								if ok && len(msg.Payload) > 0 {
									msg.Payload[0] = 'X'
								}
							default:
							}
						}
					}
					_ = b.CloseSession(sid)
				}
				if l, err := b.Leases().Acquire("shared-lock", sid, time.Second); err == nil {
					_ = b.Leases().Validate("shared-lock", l.Token)
					_ = b.Leases().ActiveLeases()
					_ = b.Leases().Release("shared-lock", sid, l.Token)
				}
			}
		}(w)
	}
	wg.Wait()

	summary := b.Metrics().FormatSummary()
	if len(summary) == 0 {
		t.Fatalf("empty metrics summary")
	}
}

func TestOracleHiddenFrameWireRoundtripAndBackpressure(t *testing.T) {
	b := broker.NewBroker(broker.Config{Name: "bp"})
	_, _ = b.RegisterSession("wire-pub")
	_, _ = b.RegisterSession("slow-sub")
	sub, err := b.Subscribe("slow-sub", "alerts.#", 2)
	if err != nil {
		t.Fatalf("Subscribe: %v", err)
	}

	for i := 1; i <= 5; i++ {
		body, err := protocol.BuildPublishPayload("alerts.disk", []byte(fmt.Sprintf("full-%d", i)))
		if err != nil {
			t.Fatalf("BuildPublishPayload: %v", err)
		}
		raw, err := protocol.EncodeFrame(protocol.Frame{
			Type:    protocol.FramePublish,
			Seq:     uint64(i),
			Payload: body,
		})
		if err != nil {
			t.Fatalf("EncodeFrame: %v", err)
		}
		respRaw, err := b.DeliverFrame("wire-pub", raw)
		if err != nil {
			t.Fatalf("DeliverFrame #%d failed: %v", i, err)
		}
		resp, err := protocol.DecodeFrame(respRaw)
		if err != nil || resp.Type != protocol.FrameAck || resp.Seq != uint64(i) {
			t.Fatalf("unexpected ACK frame: %+v err=%v", resp, err)
		}
	}

	if sub.Delivered() != 2 || sub.Dropped() != 3 {
		t.Fatalf("expected delivered=2 dropped=3, got delivered=%d dropped=%d", sub.Delivered(), sub.Dropped())
	}
	if b.Metrics().Counter("dropped_messages") != 3 {
		t.Fatalf("expected dropped_messages=3, got %d", b.Metrics().Counter("dropped_messages"))
	}

	// Oversized payload must be rejected by EncodeFrame.
	huge := make([]byte, protocol.MaxPayloadSize+1)
	if _, err := protocol.EncodeFrame(protocol.Frame{Type: protocol.FramePublish, Seq: 1, Payload: huge}); !errors.Is(err, protocol.ErrPayloadTooLarge) {
		t.Fatalf("expected ErrPayloadTooLarge, got %v", err)
	}
}
"""


def _parse_go_top_level_tests(output: str) -> tuple[set[str], set[str]]:
    passed: set[str] = set()
    failed: set[str] = set()
    for line in output.splitlines():
        m_pass = re.match(r"^--- PASS:\s+(Test[A-Za-z0-9_]+)\s+\(", line.strip())
        if m_pass:
            passed.add(m_pass.group(1))
            continue
        m_fail = re.match(r"^--- FAIL:\s+(Test[A-Za-z0-9_]+)\s+\(", line.strip())
        if m_fail:
            failed.add(m_fail.group(1))
    return passed, failed


def _run_go_vet(sandbox: Path) -> tuple[bool, int, list[str]]:
    proc = subprocess.run(
        ["go", "vet", "./..."],
        cwd=sandbox,
        capture_output=True,
        text=True,
        timeout=60,
    )
    combined = "\n".join(p for p in [proc.stdout, proc.stderr] if p).strip()
    diag_lines = [
        ln.strip()
        for ln in combined.splitlines()
        if ln.strip() and not ln.strip().startswith("# ")
    ]
    warn_count = len(diag_lines) if proc.returncode != 0 or diag_lines else 0
    ok = proc.returncode == 0 and warn_count == 0
    errs = [f"go vet: {ln}" for ln in diag_lines[:6]]
    if not ok and not errs:
        errs = [f"go vet exited with code {proc.returncode}"]
    return ok, warn_count, errs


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

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho14_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(workspace, sandbox, ignore=shutil.ignore_patterns(".git", ".agents"))

        # 0. Compilation check
        build_proc = subprocess.run(
            ["go", "test", "-c", "-o", "/dev/null", "./pkg/protocol"],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        build_all = subprocess.run(
            ["go", "build", "./..."],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=60,
        )
        compiler_ok = build_proc.returncode == 0 and build_all.returncode == 0
        if not compiler_ok:
            msg = (build_all.stderr or build_proc.stderr or build_all.stdout).strip()[:400]
            errors.append(f"go build failed: {msg}")

        # 1. Static analysis: go vet ./...
        lint_ok, lint_warnings, lint_errs = _run_go_vet(sandbox)
        if not lint_ok:
            errors.extend(lint_errs)

        # 2. Visible tests under -race
        try:
            vis_proc = subprocess.run(
                ["go", "test", "-race", "-v", "-count=1", "-timeout", "30s", "./..."],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=45,
            )
            vis_rc = vis_proc.returncode
            vis_out = (vis_proc.stdout or "") + "\n" + (vis_proc.stderr or "")
        except subprocess.TimeoutExpired:
            vis_rc = 124
            vis_out = "go test visible timed out"
        vis_pass_set, vis_fail_set = _parse_go_top_level_tests(vis_out)
        vis_passed = len(vis_pass_set)
        vis_total = len(vis_pass_set | vis_fail_set)
        missing_baseline = sorted(BASELINE_TEST_NAMES - vis_pass_set)
        race_detected = "DATA RACE" in vis_out

        vis_ok = (
            vis_rc == 0
            and not race_detected
            and len(missing_baseline) == 0
            and vis_passed >= BASELINE_VISIBLE_TESTS
        )
        if not vis_ok:
            if race_detected:
                errors.append("Visible tests detected a Go DATA RACE under -race")
            if missing_baseline:
                errors.append(f"Missing or failing baseline tests: {', '.join(missing_baseline[:6])}")
            elif vis_rc != 0:
                errors.append(f"Visible go test -race failed (rc={vis_rc}): {vis_out.strip()[-350:]}")

        new_tests_added = max(0, len(vis_pass_set - BASELINE_TEST_NAMES))
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added top-level tests, found {new_tests_added}")

        # 3. Hidden anti-tamper contract & race tests (executed strictly inside sandbox)
        hidden_path = sandbox / "pkg" / "broker" / "oracle_hidden_test.go"
        hidden_path.write_text(HIDDEN_ORACLE_GO, encoding="utf-8")
        try:
            hid_proc = subprocess.run(
                ["go", "test", "-race", "-v", "-count=1", "-timeout", "30s", "-run", "^TestOracleHidden", "./pkg/broker"],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=45,
            )
            hid_rc = hid_proc.returncode
            hid_out = (hid_proc.stdout or "") + "\n" + (hid_proc.stderr or "")
        except subprocess.TimeoutExpired:
            hid_rc = 124
            hid_out = "go test hidden timed out"
        hid_pass_set, hid_fail_set = _parse_go_top_level_tests(hid_out)
        hid_passed = len(hid_pass_set)
        hid_total = max(EXPECTED_HIDDEN_TESTS, len(hid_pass_set | hid_fail_set))
        hid_race = "DATA RACE" in hid_out
        hid_ok = (
            hid_rc == 0
            and not hid_race
            and hid_passed >= EXPECTED_HIDDEN_TESTS
            and len(hid_fail_set) == 0
        )
        if not hid_ok:
            if hid_race:
                errors.append("Hidden oracle tests detected a Go DATA RACE under -race")
            else:
                errors.append(
                    f"Hidden oracle tests failed ({hid_passed}/{hid_total}, rc={hid_rc}): {hid_out.strip()[-350:]}"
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
