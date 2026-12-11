#!/usr/bin/env python3
"""Independent v2.0 quality-hardened verification oracle for HO18_go_enterprise_service_bugfix."""
from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

BASELINE_VISIBLE_TESTS = 37
MIN_NEW_TESTS = 2
EXPECTED_HIDDEN_TESTS = 12

BASELINE_TEST_NAMES = {
    # internal/dag
    "TestWorkflowDAGValidationAndCycleDetection",
    "TestPlannerWavesAndCriticalPath",
    "TestNextReadyNodesWithConditionsAndFailureBranch",
    "TestPredicateParserAndEvaluation",
    "TestSubgraphAndAncestors",
    "TestDiffDAGsBlastRadius",
    # internal/gateway
    "TestGatewayAuthHealthAndMetrics",
    "TestGatewayIdempotencyReplayAndConflict",
    "TestGatewayLeaseFencingAndErrorMapping",
    # internal/health
    "TestCircuitBreakerTransitionsAndHalfOpenCap",
    "TestCircuitBreakerExponentialCooldown",
    "TestMonitorFlapDampingAndCriticalWeighting",
    "TestWatchdogAlertDeduplication",
    # internal/metrics
    "TestHistogramQuantilesAndMerge",
    "TestRegistryConcurrencyCardinalityAndExport",
    "TestSLOEvaluatorAndRollingRateTracker",
    # internal/model
    "TestJobStateTransitions",
    "TestJobSpecValidationAndClone",
    "TestPriorityParsingAndWeights",
    "TestTenantRegistryLifecycle",
    "TestCanonicalCodecAndSnapshotIntegrity",
    "TestEngineErrorsAndFingerprint",
    # internal/ratelimit
    "TestTokenBucketRefillAndReserve",
    "TestSlidingWindowLimiterInterpolation",
    "TestLeakyBucketPacingAndOverflow",
    "TestQuotaManagerIdleEviction",
    "TestQuotaManagerBurstBorrowAndConcurrencyGuards",
    # internal/scheduler
    "TestFairPriorityQueueOrderingAndAging",
    "TestBackoffCalculatorAndRetryBudget",
    "TestWorkerRegistryLifecycleAndDrain",
    "TestOrchestratorBasicSubmitDispatchComplete",
    "TestLeaseManagerConcurrentRenewAndSweepRace",
    "TestOrchestratorFencedCompletionQuotaAndRecovery",
    "TestWorkflowRunnerDiamondProgression",
    # internal/wal
    "TestRecordEncodeDecodeAndCorruption",
    "TestWALBasicAppendAndReplayFromLSN",
    "TestWALRecoveryOrderingAndCompactionFences",
}

HIDDEN_CONTRACT_TEST = r"""package chronoflow_hidden_test

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/chronoflow/engine/internal/gateway"
	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
	"github.com/chronoflow/engine/internal/scheduler"
	"github.com/chronoflow/engine/internal/wal"
)

func TestHiddenQuotaConcurrencyRejectionPreservesTokens(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	qm := ratelimit.NewQuotaManager(ratelimit.DefaultGlobalQuotaConfig(), clk)
	if err := qm.ConfigureTenant("alpha", model.QuotaProfile{
		RatePerSec:  0,
		Burst:       20,
		MaxInFlight: 3,
	}); err != nil {
		t.Fatalf("ConfigureTenant: %v", err)
	}

	res, err := qm.Acquire("alpha", model.PriorityNormal, 3)
	if err != nil {
		t.Fatalf("Acquire initial: %v", err)
	}
	for i := 0; i < 5; i++ {
		if _, err := qm.Acquire("alpha", model.PriorityNormal, 2); !errors.Is(err, model.ErrQuotaExceeded) {
			t.Fatalf("attempt %d: expected ErrQuotaExceeded, got %v", i, err)
		}
	}

	snap, err := qm.Snapshot("alpha")
	if err != nil {
		t.Fatalf("Snapshot: %v", err)
	}
	if math.Abs(snap.AvailableTokens-17.0) > 1e-6 {
		t.Fatalf("available tokens = %v, want 17.0 (concurrency rejections must not burn tokens)", snap.AvailableTokens)
	}
	if !qm.Release(res) {
		t.Fatal("Release failed")
	}
	res2, err := qm.Acquire("alpha", model.PriorityNormal, 3)
	if err != nil {
		t.Fatalf("Acquire after release failed: %v", err)
	}
	_ = qm.Release(res2)
}

func TestHiddenQuotaGlobalInFlightRejectionPreservesTokens(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	cfg := ratelimit.DefaultGlobalQuotaConfig()
	cfg.GlobalMaxInFlight = 4
	qm := ratelimit.NewQuotaManager(cfg, clk)

	_ = qm.ConfigureTenant("t-a", model.QuotaProfile{RatePerSec: 0, Burst: 10, MaxInFlight: 10})
	_ = qm.ConfigureTenant("t-b", model.QuotaProfile{RatePerSec: 0, Burst: 10, MaxInFlight: 10})

	ra, err := qm.Acquire("t-a", model.PriorityNormal, 4)
	if err != nil {
		t.Fatalf("Acquire t-a: %v", err)
	}
	if _, err := qm.Acquire("t-b", model.PriorityHigh, 2); !errors.Is(err, model.ErrQuotaExceeded) {
		t.Fatalf("expected global ErrQuotaExceeded for t-b, got %v", err)
	}
	snapB, _ := qm.Snapshot("t-b")
	if math.Abs(snapB.AvailableTokens-10.0) > 1e-6 {
		t.Fatalf("global in-flight rejection burned t-b tokens: got %v want 10.0", snapB.AvailableTokens)
	}
	_ = qm.Release(ra)
}

func TestHiddenQuotaBurstBorrowDeficitAndCap(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	cfg := ratelimit.DefaultGlobalQuotaConfig()
	cfg.BurstPoolRate = 0
	cfg.BurstPoolCapacity = 20
	qm := ratelimit.NewQuotaManager(cfg, clk)

	_ = qm.ConfigureTenant("borrower", model.QuotaProfile{
		RatePerSec:       0,
		Burst:            10,
		MaxInFlight:      50,
		AllowBurstBorrow: true,
		MaxBurstBorrow:   6,
	})
	_ = qm.ConfigureTenant("noborrow", model.QuotaProfile{
		RatePerSec:       0,
		Burst:            4,
		MaxInFlight:      50,
		AllowBurstBorrow: false,
		MaxBurstBorrow:   10,
	})

	// PriorityNormal cannot borrow even when AllowBurstBorrow is true.
	r1, err := qm.Acquire("borrower", model.PriorityNormal, 8)
	if err != nil {
		t.Fatalf("r1: %v", err)
	}
	if _, err := qm.Acquire("borrower", model.PriorityNormal, 5); !errors.Is(err, model.ErrQuotaExceeded) {
		t.Fatalf("PriorityNormal must not borrow from global pool, got %v", err)
	}

	// PriorityCritical with AllowBurstBorrow=false must not borrow.
	if _, err := qm.Acquire("noborrow", model.PriorityCritical, 6); !errors.Is(err, model.ErrQuotaExceeded) {
		t.Fatalf("AllowBurstBorrow=false must not borrow, got %v", err)
	}

	// Borrower has 2 tokens left; asking for 7 needs deficit=5 <= MaxBurstBorrow(6).
	r2, err := qm.Acquire("borrower", model.PriorityHigh, 7)
	if err != nil {
		t.Fatalf("deficit borrow failed: %v", err)
	}
	if math.Abs(r2.TenantTokens-2.0) > 1e-6 || math.Abs(r2.BorrowedTokens-5.0) > 1e-6 {
		t.Fatalf("borrow split = (%v, %v), want (2, 5)", r2.TenantTokens, r2.BorrowedTokens)
	}
	if gs := qm.GlobalSnapshot(); math.Abs(gs.BurstPoolAvailable-15.0) > 1e-6 {
		t.Fatalf("global pool remaining = %v, want 15.0", gs.BurstPoolAvailable)
	}

	// Exceeding MaxBurstBorrow (deficit=7 > 6) must reject without altering global pool.
	if _, err := qm.Acquire("borrower", model.PriorityCritical, 7); !errors.Is(err, model.ErrQuotaExceeded) {
		t.Fatalf("expected ErrQuotaExceeded above MaxBurstBorrow, got %v", err)
	}
	if gs := qm.GlobalSnapshot(); math.Abs(gs.BurstPoolAvailable-15.0) > 1e-6 {
		t.Fatalf("rejected borrow modified global pool: got %v want 15.0", gs.BurstPoolAvailable)
	}

	_ = qm.Release(r1)
	_ = qm.Release(r2)
}

func TestHiddenQuotaReleaseIdempotentAndConcurrent(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	qm := ratelimit.NewQuotaManager(ratelimit.DefaultGlobalQuotaConfig(), clk)
	_ = qm.ConfigureTenant("conc", model.QuotaProfile{
		RatePerSec:  10000,
		Burst:       10000,
		MaxInFlight: 100,
	})

	resList := make([]ratelimit.Reservation, 40)
	for i := range resList {
		r, err := qm.Acquire("conc", model.PriorityNormal, 2)
		if err != nil {
			t.Fatalf("Acquire %d: %v", i, err)
		}
		resList[i] = r
	}

	var releasedCount atomic.Int32
	var wg sync.WaitGroup
	for _, res := range resList {
		for g := 0; g < 4; g++ {
			wg.Add(1)
			go func(r ratelimit.Reservation) {
				defer wg.Done()
				if qm.Release(r) {
					releasedCount.Add(1)
				}
			}(res)
		}
	}
	wg.Wait()

	if releasedCount.Load() != 40 {
		t.Fatalf("expected exactly 40 true releases, got %d", releasedCount.Load())
	}
	if qm.Release(ratelimit.Reservation{ID: "non-existent", TenantID: "conc", Units: 5}) {
		t.Fatal("unknown reservation Release must return false")
	}
	snap, _ := qm.Snapshot("conc")
	gs := qm.GlobalSnapshot()
	if snap.InFlight != 0 || gs.GlobalInFlight != 0 {
		t.Fatalf("expected zero in-flight after concurrent duplicate releases, got tenant=%d global=%d", snap.InFlight, gs.GlobalInFlight)
	}
}

func TestHiddenWALNumericSegmentOrderingAndReplay(t *testing.T) {
	dir := t.TempDir()
	w, err := wal.Open(wal.Options{Dir: dir, MaxSegmentBytes: 120})
	if err != nil {
		t.Fatalf("wal.Open: %v", err)
	}

	const total = 18
	for i := 1; i <= total; i++ {
		lsn, err := w.Append(wal.Record{
			Op:       wal.OpJobSubmitted,
			JobID:    model.JobID(fmt.Sprintf("job-%02d", i)),
			TenantID: "t1",
			Payload:  bytes.Repeat([]byte("z"), 100),
		})
		if err != nil {
			t.Fatalf("Append %d: %v", i, err)
		}
		if lsn != uint64(i) {
			t.Fatalf("Append %d assigned LSN %d", i, lsn)
		}
	}
	_ = w.Close()

	reopened, err := wal.Open(wal.Options{Dir: dir, MaxSegmentBytes: 120})
	if err != nil {
		t.Fatalf("reopen: %v", err)
	}
	defer func() { _ = reopened.Close() }()

	if reopened.LastLSN() != total {
		t.Fatalf("reopened LastLSN = %d, want %d", reopened.LastLSN(), total)
	}

	var gotLSNs []uint64
	if err := reopened.Replay(0, func(r wal.Record) error {
		gotLSNs = append(gotLSNs, r.LSN)
		return nil
	}); err != nil {
		t.Fatalf("Replay(0): %v", err)
	}
	if len(gotLSNs) != total {
		t.Fatalf("replayed %d records, want %d", len(gotLSNs), total)
	}
	for i, lsn := range gotLSNs {
		if lsn != uint64(i+1) {
			t.Fatalf("out-of-order replay at index %d: got LSN %d want %d", i, lsn, i+1)
		}
	}

	// Partial replay starting across multi-digit boundary.
	var tail []uint64
	if err := reopened.Replay(11, func(r wal.Record) error {
		tail = append(tail, r.LSN)
		return nil
	}); err != nil {
		t.Fatalf("Replay(11): %v", err)
	}
	if len(tail) != 8 || tail[0] != 11 || tail[7] != 18 {
		t.Fatalf("Replay(11) = %v, want [11..18]", tail)
	}
}

func TestHiddenWALTornTailRecoveryVsMidCorruption(t *testing.T) {
	// Case 1: Torn tail on final active segment is truncated cleanly.
	dir1 := t.TempDir()
	w1, err := wal.Open(wal.Options{Dir: dir1, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("Open dir1: %v", err)
	}
	_, _ = w1.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "a1", TenantID: "t1", Payload: []byte("one")})
	_, _ = w1.Rotate()
	_, _ = w1.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "a2", TenantID: "t1", Payload: []byte("two")})
	seg2Path := w1.SegmentPath(2)
	_ = w1.Close()

	partial, _ := wal.EncodeFrame(wal.Record{LSN: 3, Op: wal.OpJobSubmitted, JobID: "a3", TenantID: "t1", Payload: []byte("torn-tail-bytes")})
	f, err := os.OpenFile(seg2Path, os.O_APPEND|os.O_WRONLY, 0o644)
	if err != nil {
		t.Fatalf("OpenFile seg2: %v", err)
	}
	_, _ = f.Write(partial[:20])
	_ = f.Close()

	r1, err := wal.Open(wal.Options{Dir: dir1, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("reopen dir1: %v", err)
	}
	var recovered []model.JobID
	if err := r1.Replay(0, func(rec wal.Record) error {
		recovered = append(recovered, rec.JobID)
		return nil
	}); err != nil {
		t.Fatalf("expected clean torn-tail recovery on final segment, got: %v", err)
	}
	if len(recovered) != 2 || recovered[0] != "a1" || recovered[1] != "a2" {
		t.Fatalf("recovered = %v, want [a1 a2]", recovered)
	}
	lsnAfter, err := r1.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "a4", TenantID: "t1", Payload: []byte("ok")})
	if err != nil || lsnAfter != 3 {
		t.Fatalf("Append after torn tail = (%d, %v), want (3, nil)", lsnAfter, err)
	}
	_ = r1.Close()

	// Case 2: Bitflip CRC corruption inside a sealed segment MUST return ErrCorruptWAL.
	dir2 := t.TempDir()
	w2, _ := wal.Open(wal.Options{Dir: dir2, MaxSegmentBytes: 4096})
	_, _ = w2.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "b1", TenantID: "t1", Payload: []byte("payload-corrupt-test")})
	_, _ = w2.Rotate()
	_, _ = w2.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "b2", TenantID: "t1", Payload: []byte("clean")})
	seg1Path := w2.SegmentPath(1)
	_ = w2.Close()

	raw, err := os.ReadFile(seg1Path)
	if err != nil {
		t.Fatalf("ReadFile seg1: %v", err)
	}
	raw[len(raw)-6] ^= 0xFF
	if err := os.WriteFile(seg1Path, raw, 0o644); err != nil {
		t.Fatalf("WriteFile seg1: %v", err)
	}

	r2, err := wal.Open(wal.Options{Dir: dir2, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("reopen dir2: %v", err)
	}
	defer func() { _ = r2.Close() }()
	if err := r2.Replay(0, func(wal.Record) error { return nil }); !errors.Is(err, model.ErrCorruptWAL) {
		t.Fatalf("expected ErrCorruptWAL on sealed segment corruption, got %v", err)
	}

	// Case 3: Truncation in a non-final sealed segment MUST return ErrTruncatedRecord.
	dir3 := t.TempDir()
	w3, _ := wal.Open(wal.Options{Dir: dir3, MaxSegmentBytes: 4096})
	_, _ = w3.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "c1", TenantID: "t1", Payload: []byte("ok")})
	_, _ = w3.Rotate()
	_, _ = w3.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "c2", TenantID: "t1", Payload: []byte("ok")})
	s1p := w3.SegmentPath(1)
	_ = w3.Close()

	f3, _ := os.OpenFile(s1p, os.O_APPEND|os.O_WRONLY, 0o644)
	_, _ = f3.Write(partial[:15])
	_ = f3.Close()

	r3, _ := wal.Open(wal.Options{Dir: dir3, MaxSegmentBytes: 4096})
	defer func() { _ = r3.Close() }()
	if err := r3.Replay(0, func(wal.Record) error { return nil }); !errors.Is(err, model.ErrTruncatedRecord) {
		t.Fatalf("expected ErrTruncatedRecord on non-final sealed segment truncation, got %v", err)
	}
}

func TestHiddenWALCompactorPreservesMaxFenceAcrossTerminalOps(t *testing.T) {
	dir := t.TempDir()
	w, err := wal.Open(wal.Options{Dir: dir, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal.Open: %v", err)
	}
	defer func() { _ = w.Close() }()

	_, _ = w.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "j-a", TenantID: "t1", Payload: []byte(`{"id":"j-a","tenant_id":"t1"}`)})
	_, _ = w.Append(wal.Record{Op: wal.OpLeaseAcquired, JobID: "j-a", TenantID: "t1", FenceToken: 4})
	_, _ = w.Append(wal.Record{Op: wal.OpJobFailed, JobID: "j-a", TenantID: "t1", FenceToken: 4})
	_, _ = w.Append(wal.Record{Op: wal.OpLeaseAcquired, JobID: "j-a", TenantID: "t1", FenceToken: 19})
	_, _ = w.Append(wal.Record{Op: wal.OpJobCancelled, JobID: "j-a", TenantID: "t1", FenceToken: 0})
	_, _ = w.Rotate()

	comp := wal.NewCompactor(nil)
	sum1, err := comp.Compact(w, 1)
	if err != nil {
		t.Fatalf("Compact round 1: %v", err)
	}
	if sum1.MaxFenceToken != 19 {
		t.Fatalf("round 1 MaxFenceToken = %d, want 19", sum1.MaxFenceToken)
	}

	// Second compaction merging a prior checkpoint + a new lower-fence job must still retain max fence 19.
	_, _ = w.Append(wal.Record{Op: wal.OpJobSubmitted, JobID: "j-b", TenantID: "t1", Payload: []byte(`{"id":"j-b","tenant_id":"t1"}`)})
	_, _ = w.Rotate()
	sum2, err := comp.Compact(w, 2)
	if err != nil {
		t.Fatalf("Compact round 2: %v", err)
	}
	if sum2.MaxFenceToken != 19 {
		t.Fatalf("round 2 MaxFenceToken = %d, want 19", sum2.MaxFenceToken)
	}

	var ckpt wal.Record
	_ = w.Replay(0, func(r wal.Record) error {
		if r.Op == wal.OpSnapshotCheckpoint {
			ckpt = r
		}
		return nil
	})
	if ckpt.FenceToken != 19 {
		t.Fatalf("checkpoint record FenceToken = %d, want 19", ckpt.FenceToken)
	}
	snap, err := wal.DecodeCheckpointSnapshot(ckpt.Payload)
	if err != nil {
		t.Fatalf("DecodeCheckpointSnapshot: %v", err)
	}
	if snap.MaxFenceToken != 19 {
		t.Fatalf("CheckpointSnapshot.MaxFenceToken = %d, want 19", snap.MaxFenceToken)
	}
}

func TestHiddenLeaseManagerRaceStressAndDefensiveClones(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	lm := scheduler.NewLeaseManager(clk)

	lease, err := lm.Acquire("stress-job", "w1", 1, 30*time.Second)
	if err != nil {
		t.Fatalf("Acquire: %v", err)
	}
	// Mutating returned pointer must never corrupt internal state.
	lease.FenceToken = 999999
	lease.WorkerID = "tampered"
	got, ok := lm.GetLease("stress-job")
	if !ok || got.FenceToken != 1 || got.WorkerID != "w1" {
		t.Fatalf("internal lease state mutated via returned pointer: %+v", got)
	}

	var wg sync.WaitGroup
	for g := 0; g < 10; g++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for i := 0; i < 80; i++ {
				if l, err := lm.Renew("stress-job", "w1", 1, 30*time.Second); err == nil {
					l.RenewCount = -1
					_ = l.ExpiresAt
				}
				if l, ok := lm.GetLease("stress-job"); ok {
					l.WorkerID = "mut"
					_ = l.RenewCount
				}
				for _, al := range lm.ActiveLeases() {
					al.FenceToken = 0
				}
				lm.RestoreFenceFloor(uint64(id))
			}
		}(g)
	}
	wg.Wait()

	clk.Advance(45 * time.Second)
	expired := lm.SweepExpired()
	if len(expired) != 1 || lm.WorkerLeaseCount("w1") != 0 {
		t.Fatalf("after sweep: expired=%d workerCount=%d", len(expired), lm.WorkerLeaseCount("w1"))
	}
}

func TestHiddenLeaseManagerFenceExpiryAndMonotonicFloor(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	lm := scheduler.NewLeaseManager(clk)

	lm.RestoreFenceFloor(100)
	lm.RestoreFenceFloor(42)
	if lm.CurrentFence() != 100 {
		t.Fatalf("RestoreFenceFloor regressed counter: got %d want 100", lm.CurrentFence())
	}

	l, err := lm.Acquire("j-fence", "w1", 1, 5*time.Second)
	if err != nil || l.FenceToken != 101 {
		t.Fatalf("Acquire = (%+v, %v), want FenceToken=101", l, err)
	}

	// Precedence checks: fenceToken==0 -> ErrStaleFenceToken, wrong fence -> ErrStaleFenceToken, wrong worker -> ErrConflict.
	if _, err := lm.Renew("j-fence", "w1", 0, 5*time.Second); !errors.Is(err, model.ErrStaleFenceToken) {
		t.Fatalf("Renew fence=0 got %v, want ErrStaleFenceToken", err)
	}
	if _, err := lm.Renew("j-fence", "w2", 50, 5*time.Second); !errors.Is(err, model.ErrStaleFenceToken) {
		t.Fatalf("Renew stale fence + wrong worker got %v, want ErrStaleFenceToken", err)
	}
	if _, err := lm.Renew("j-fence", "w2", 101, 5*time.Second); !errors.Is(err, model.ErrConflict) {
		t.Fatalf("Renew matching fence + wrong worker got %v, want ErrConflict", err)
	}

	if _, err := lm.ValidateAndRelease("j-fence", "w1", 0); !errors.Is(err, model.ErrStaleFenceToken) {
		t.Fatalf("ValidateAndRelease fence=0 got %v, want ErrStaleFenceToken", err)
	}
	if _, err := lm.ValidateAndRelease("j-fence", "w2", 101); !errors.Is(err, model.ErrConflict) {
		t.Fatalf("ValidateAndRelease wrong worker got %v, want ErrConflict", err)
	}

	clk.Advance(5 * time.Second)
	if _, err := lm.Renew("j-fence", "w1", 101, 5*time.Second); !errors.Is(err, model.ErrLeaseExpired) {
		t.Fatalf("Renew at exact expiry got %v, want ErrLeaseExpired", err)
	}
	if _, err := lm.ValidateAndRelease("j-fence", "w1", 101); !errors.Is(err, model.ErrLeaseExpired) {
		t.Fatalf("ValidateAndRelease after expiry got %v, want ErrLeaseExpired", err)
	}
}

func TestHiddenOrchestratorQuotaRollbackAndRetryLifecycle(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	w, err := wal.Open(wal.Options{Dir: t.TempDir(), MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal.Open: %v", err)
	}
	defer func() { _ = w.Close() }()

	orch := scheduler.NewOrchestrator(scheduler.DefaultOrchestratorConfig(), clk, nil, nil, w, nil, nil)
	_ = orch.RegisterTenant(model.TenantConfig{
		ID:   "t-life",
		Name: "Lifecycle",
		Tier: model.TierStandard,
		Quota: model.QuotaProfile{
			RatePerSec:    100,
			Burst:         100,
			MaxInFlight:   2,
			MaxQueueDepth: 1,
		},
	})
	_ = orch.RegisterWorker(scheduler.WorkerInfo{ID: "w1", MaxConcurrency: 4})

	ctx := context.Background()
	rp := model.RetryPolicy{MaxAttempts: 2, InitialBackoff: 0, MaxBackoff: 0, Multiplier: 1.0}
	if _, err := orch.SubmitJob(ctx, model.JobSpec{ID: "j1", TenantID: "t-life", Priority: model.PriorityNormal, RetryPolicy: rp}); err != nil {
		t.Fatalf("SubmitJob j1: %v", err)
	}
	// Duplicate ID must roll back quota (InFlight stays 1).
	if _, err := orch.SubmitJob(ctx, model.JobSpec{ID: "j1", TenantID: "t-life", Priority: model.PriorityNormal, RetryPolicy: rp}); !errors.Is(err, model.ErrConflict) {
		t.Fatalf("duplicate SubmitJob got %v, want ErrConflict", err)
	}
	// Queue depth limit=1 rejection must roll back quota (InFlight stays 1).
	if _, err := orch.SubmitJob(ctx, model.JobSpec{ID: "j-qfull", TenantID: "t-life", Priority: model.PriorityNormal, RetryPolicy: rp}); !errors.Is(err, model.ErrQueueFull) {
		t.Fatalf("queue full SubmitJob got %v, want ErrQueueFull", err)
	}
	if snap, _ := orch.Quota().Snapshot("t-life"); snap.InFlight != 1 {
		t.Fatalf("InFlight after failed submits = %d, want 1", snap.InFlight)
	}

	// Dispatch attempt 1 and fail -> re-queued for retry -> InFlight must remain 1!
	_, l1, err := orch.DispatchNext(ctx, "w1", 5*time.Second)
	if err != nil {
		t.Fatalf("Dispatch 1: %v", err)
	}
	rec1, err := orch.CompleteJob(ctx, model.CompletionRequest{
		JobID:      "j1",
		WorkerID:   "w1",
		FenceToken: l1.FenceToken,
		Succeeded:  false,
		ErrorMsg:   "transient",
	})
	if err != nil || rec1.State != model.JobStateQueued {
		t.Fatalf("retry transition = (%+v, %v), want Queued", rec1, err)
	}
	if snap, _ := orch.Quota().Snapshot("t-life"); snap.InFlight != 1 {
		t.Fatalf("InFlight during retry = %d, want 1", snap.InFlight)
	}

	// Attempt 2 fails -> DeadLettered -> InFlight drops to 0!
	_, l2, err := orch.DispatchNext(ctx, "w1", 5*time.Second)
	if err != nil {
		t.Fatalf("Dispatch 2: %v", err)
	}
	rec2, err := orch.CompleteJob(ctx, model.CompletionRequest{
		JobID:      "j1",
		WorkerID:   "w1",
		FenceToken: l2.FenceToken,
		Succeeded:  false,
		ErrorMsg:   "fatal",
	})
	if err != nil || rec2.State != model.JobStateDeadLettered {
		t.Fatalf("dead-letter transition = (%+v, %v), want DeadLettered", rec2, err)
	}
	if snap, _ := orch.Quota().Snapshot("t-life"); snap.InFlight != 0 {
		t.Fatalf("InFlight after DeadLettered = %d, want 0", snap.InFlight)
	}

	// Submit j2 and cancel -> InFlight returns to 0!
	if _, err := orch.SubmitJob(ctx, model.JobSpec{ID: "j2", TenantID: "t-life", Priority: model.PriorityNormal}); err != nil {
		t.Fatalf("SubmitJob j2: %v", err)
	}
	if _, err := orch.CancelJob(ctx, "j2", "user abort"); err != nil {
		t.Fatalf("CancelJob j2: %v", err)
	}
	if snap, _ := orch.Quota().Snapshot("t-life"); snap.InFlight != 0 {
		t.Fatalf("InFlight after CancelJob = %d, want 0", snap.InFlight)
	}
}

func TestHiddenOrchestratorRecoveryFenceContinuityAfterCompaction(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	walDir := t.TempDir()
	w, err := wal.Open(wal.Options{Dir: walDir, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal.Open: %v", err)
	}

	orch := scheduler.NewOrchestrator(scheduler.DefaultOrchestratorConfig(), clk, nil, nil, w, nil, nil)
	_ = orch.RegisterTenant(model.TenantConfig{ID: "t1", Name: "T1", Tier: model.TierEnterprise, Quota: model.DefaultQuotaForTier(model.TierEnterprise)})
	_ = orch.RegisterWorker(scheduler.WorkerInfo{ID: "w1", MaxConcurrency: 8})

	ctx := context.Background()
	var highestFence uint64
	for i := 1; i <= 4; i++ {
		id := model.JobID(fmt.Sprintf("pre-%d", i))
		_, _ = orch.SubmitJob(ctx, model.JobSpec{ID: id, TenantID: "t1", Priority: model.PriorityNormal})
		_, l, err := orch.DispatchNext(ctx, "w1", 10*time.Second)
		if err != nil {
			t.Fatalf("dispatch %s: %v", id, err)
		}
		if l.FenceToken > highestFence {
			highestFence = l.FenceToken
		}
		if i < 4 {
			_, _ = orch.CancelJob(ctx, id, "cancelled")
		}
	}

	// Rotate and compact sealed segments so only checkpoint carries pre-crash fence ceiling.
	_, _ = w.Rotate()
	comp := wal.NewCompactor(clk.Now)
	sum, err := comp.Compact(w, 1)
	if err != nil {
		t.Fatalf("Compact: %v", err)
	}
	if sum.MaxFenceToken != highestFence {
		t.Fatalf("compacted MaxFenceToken = %d, want %d", sum.MaxFenceToken, highestFence)
	}
	_ = w.Close()

	// Restart into a fresh Orchestrator + WAL and run Recover.
	w2, err := wal.Open(wal.Options{Dir: walDir, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("reopen WAL: %v", err)
	}
	defer func() { _ = w2.Close() }()

	orch2 := scheduler.NewOrchestrator(scheduler.DefaultOrchestratorConfig(), clk, nil, nil, w2, nil, nil)
	_ = orch2.RegisterTenant(model.TenantConfig{ID: "t1", Name: "T1", Tier: model.TierEnterprise, Quota: model.DefaultQuotaForTier(model.TierEnterprise)})
	_ = orch2.RegisterWorker(scheduler.WorkerInfo{ID: "w2", MaxConcurrency: 8})

	if err := orch2.Recover(ctx); err != nil {
		t.Fatalf("Recover: %v", err)
	}

	job, newLease, err := orch2.DispatchNext(ctx, "w2", 10*time.Second)
	if err != nil {
		t.Fatalf("post-recovery DispatchNext: %v", err)
	}
	if newLease.FenceToken <= highestFence {
		t.Fatalf("post-recovery FenceToken %d did not exceed pre-crash compacted ceiling %d", newLease.FenceToken, highestFence)
	}

	// Old zombie worker from pre-crash cannot complete recovered job.
	if _, err := orch2.CompleteJob(ctx, model.CompletionRequest{
		JobID:      job.Spec.ID,
		WorkerID:   "w1",
		FenceToken: highestFence,
		Succeeded:  true,
	}); !errors.Is(err, model.ErrStaleFenceToken) {
		t.Fatalf("expected ErrStaleFenceToken for pre-crash zombie worker, got %v", err)
	}
}

func TestHiddenGatewayEndToEndFencingAndHTTPStatusCodes(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 4, 1, 10, 0, 0, 0, time.UTC))
	w, err := wal.Open(wal.Options{Dir: t.TempDir(), MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal.Open: %v", err)
	}
	defer func() { _ = w.Close() }()

	orch := scheduler.NewOrchestrator(scheduler.DefaultOrchestratorConfig(), clk, nil, nil, w, nil, nil)
	_ = orch.RegisterTenant(model.TenantConfig{
		ID:   "corp",
		Name: "Corp",
		Tier: model.TierStandard,
		Quota: model.QuotaProfile{
			RatePerSec:  100,
			Burst:       100,
			MaxInFlight: 1,
		},
	})
	_ = orch.RegisterWorker(scheduler.WorkerInfo{ID: "w1", MaxConcurrency: 4})
	_ = orch.RegisterWorker(scheduler.WorkerInfo{ID: "w2", MaxConcurrency: 4})

	gw := gateway.NewGateway(gateway.DefaultGatewayConfig(), orch, clk)
	srv := httptest.NewServer(gw)
	defer srv.Close()

	postJSON := func(path string, body any) (int, map[string]any) {
		t.Helper()
		raw, _ := json.Marshal(body)
		resp, err := http.Post(srv.URL+path, "application/json", bytes.NewReader(raw))
		if err != nil {
			t.Fatalf("POST %s: %v", path, err)
		}
		defer func() { _ = resp.Body.Close() }()
		var out map[string]any
		_ = json.NewDecoder(resp.Body).Decode(&out)
		return resp.StatusCode, out
	}

	// 1. Submit job -> 201; second job exceeds MaxInFlight=1 -> 429 QUOTA_EXCEEDED.
	st, _ := postJSON("/v1/jobs", map[string]any{"id": "e2e-1", "tenant_id": "corp", "priority": "high"})
	if st != http.StatusCreated {
		t.Fatalf("submit 1 = %d, want 201", st)
	}
	st, body := postJSON("/v1/jobs", map[string]any{"id": "e2e-2", "tenant_id": "corp", "priority": "high"})
	if st != http.StatusTooManyRequests || body["code"] != "QUOTA_EXCEEDED" {
		t.Fatalf("submit 2 = (%d, %v), want (429, QUOTA_EXCEEDED)", st, body)
	}

	// 2. Dispatch to w1.
	st, disp := postJSON("/v1/dispatch", map[string]any{"worker_id": "w1", "lease_ttl_ms": 4000})
	if st != http.StatusOK {
		t.Fatalf("dispatch 1 = %d, want 200", st)
	}
	leaseMap, _ := disp["lease"].(map[string]any)
	fence1 := uint64(leaseMap["fence_token"].(float64))

	// 3. Valid heartbeat -> 200; missing fence_token -> 409 STALE_FENCE; wrong fence -> 409 STALE_FENCE.
	st, hb := postJSON("/v1/leases/e2e-1/heartbeat", map[string]any{"worker_id": "w1", "fence_token": fence1, "ttl_ms": 4000})
	if st != http.StatusOK || int(hb["renew_count"].(float64)) != 1 {
		t.Fatalf("valid heartbeat = (%d, %v)", st, hb)
	}
	st, body = postJSON("/v1/leases/e2e-1/heartbeat", map[string]any{"worker_id": "w1", "ttl_ms": 4000})
	if st != http.StatusConflict || body["code"] != "STALE_FENCE" {
		t.Fatalf("zero-fence heartbeat = (%d, %v), want (409, STALE_FENCE)", st, body)
	}
	st, body = postJSON("/v1/leases/e2e-1/heartbeat", map[string]any{"worker_id": "w1", "fence_token": fence1 + 5, "ttl_ms": 4000})
	if st != http.StatusConflict || body["code"] != "STALE_FENCE" {
		t.Fatalf("wrong-fence heartbeat = (%d, %v), want (409, STALE_FENCE)", st, body)
	}

	// 4. Expire lease -> complete returns 410 LEASE_EXPIRED.
	clk.Advance(5 * time.Second)
	st, body = postJSON("/v1/leases/e2e-1/complete", map[string]any{"worker_id": "w1", "fence_token": fence1, "succeeded": true})
	if st != http.StatusGone || body["code"] != "LEASE_EXPIRED" {
		t.Fatalf("expired complete = (%d, %v), want (410, LEASE_EXPIRED)", st, body)
	}

	// 5. Sweep & re-dispatch to w2 -> old w1 gets 409 STALE_FENCE -> w2 succeeds (200) -> quota freed so e2e-2 now succeeds (201)!
	if _, err := orch.SweepExpiredLeases(context.Background()); err != nil {
		t.Fatalf("SweepExpiredLeases: %v", err)
	}
	st, disp2 := postJSON("/v1/dispatch", map[string]any{"worker_id": "w2", "lease_ttl_ms": 5000})
	if st != http.StatusOK {
		t.Fatalf("dispatch 2 = %d, want 200", st)
	}
	fence2 := uint64(disp2["lease"].(map[string]any)["fence_token"].(float64))
	if fence2 <= fence1 {
		t.Fatalf("expected fence2 (%d) > fence1 (%d)", fence2, fence1)
	}

	st, body = postJSON("/v1/leases/e2e-1/complete", map[string]any{"worker_id": "w1", "fence_token": fence1, "succeeded": true})
	if st != http.StatusConflict || !strings.EqualFold(fmt.Sprint(body["code"]), "STALE_FENCE") {
		t.Fatalf("zombie w1 complete = (%d, %v), want (409, STALE_FENCE)", st, body)
	}

	st, done := postJSON("/v1/leases/e2e-1/complete", map[string]any{"worker_id": "w2", "fence_token": fence2, "succeeded": true})
	if st != http.StatusOK || done["state"] != "succeeded" {
		t.Fatalf("w2 complete = (%d, %v), want (200, succeeded)", st, done)
	}

	st, _ = postJSON("/v1/jobs", map[string]any{"id": "e2e-2", "tenant_id": "corp", "priority": "normal"})
	if st != http.StatusCreated {
		t.Fatalf("submit e2e-2 after quota release = %d, want 201", st)
	}
}
"""


def _parse_go_test_json(stdout: str) -> tuple[set[str], set[str], list[str]]:
    """Parse `go test -json` output into top-level passed/failed test sets and failure lines."""
    passed: set[str] = set()
    failed: set[str] = set()
    fail_snippets: list[str] = []

    for line in stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        action = ev.get("Action", "")
        test_name = ev.get("Test", "")
        if test_name and "/" not in test_name:
            if action == "pass":
                passed.add(test_name)
            elif action == "fail":
                failed.add(test_name)
        elif action == "output":
            out = ev.get("Output", "")
            if "WARNING: DATA RACE" in out or "[build failed]" in out or "FAIL\t" in out:
                if len(fail_snippets) < 6:
                    fail_snippets.append(out.strip())

    # If a test failed, ensure it is not also counted in passed.
    passed -= failed
    return passed, failed, fail_snippets


def _count_new_tests_via_git(workspace: Path, vis_total: int) -> int:
    """Count net newly added top-level `func Test...` declarations via git diff + untracked test files."""
    if not (workspace / ".git").exists():
        return max(0, vis_total - BASELINE_VISIBLE_TESTS)

    test_decl_re = re.compile(r"^func\s+Test[A-Za-z0-9_]+\s*\(")
    added = 0
    removed = 0

    diff_proc = subprocess.run(
        ["git", "diff", "HEAD", "--", "*_test.go"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=30,
    )
    if diff_proc.returncode == 0:
        for line in diff_proc.stdout.splitlines():
            if line.startswith("+++") or line.startswith("---"):
                continue
            if line.startswith("+") and test_decl_re.match(line[1:]):
                added += 1
            elif line.startswith("-") and test_decl_re.match(line[1:]):
                removed += 1

    untracked_proc = subprocess.run(
        ["git", "ls-files", "--others", "--exclude-standard", "--", "*_test.go"],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=30,
    )
    if untracked_proc.returncode == 0:
        for rel in untracked_proc.stdout.splitlines():
            rel = rel.strip()
            if not rel:
                continue
            p = workspace / rel
            if p.is_file():
                for line in p.read_text(encoding="utf-8", errors="ignore").splitlines():
                    if test_decl_re.match(line):
                        added += 1

    return max(0, added - removed)


def _run_go_vet(sandbox: Path) -> tuple[bool, int, list[str]]:
    proc = subprocess.run(
        ["go", "vet", "./..."],
        cwd=sandbox,
        capture_output=True,
        text=True,
        timeout=60,
    )
    combined = (proc.stdout + "\n" + proc.stderr).strip()
    diag_lines = [
        ln.strip()
        for ln in combined.splitlines()
        if ln.strip() and not ln.strip().startswith("# ")
    ]
    warnings = len(diag_lines)
    if proc.returncode != 0 and warnings == 0:
        warnings = 1
        diag_lines = ["go vet exited non-zero"]
    return proc.returncode == 0 and warnings == 0, warnings, diag_lines[:6]


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    compiler_ok = False
    vis_passed = 0
    vis_total = 0
    hid_passed = 0
    hid_total = EXPECTED_HIDDEN_TESTS
    lint_ok = False
    lint_warnings = 0
    new_tests_added = 0

    with tempfile.TemporaryDirectory(prefix="aice_oracle_ho18_") as td:
        sandbox = Path(td) / "repo"
        shutil.copytree(
            workspace,
            sandbox,
            ignore=shutil.ignore_patterns(".git", ".agents", "__pycache__"),
        )

        # 1. Compilation check across all packages and test binaries
        compile_proc = subprocess.run(
            ["go", "test", "-run=^$", "./..."],
            cwd=sandbox,
            capture_output=True,
            text=True,
            timeout=120,
        )
        compiler_ok = compile_proc.returncode == 0
        if not compiler_ok:
            msg = (compile_proc.stderr or compile_proc.stdout).strip()[:400]
            errors.append(f"Go compilation failed: {msg}")

        # 2. Visible test suite with race detector
        vis_ok = False
        if compiler_ok:
            vis_proc = subprocess.run(
                ["go", "test", "-race", "-count=1", "-v", "-json", "./..."],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=180,
            )
            passed_set, failed_set, snippets = _parse_go_test_json(vis_proc.stdout)
            vis_passed = len(passed_set)
            vis_total = len(passed_set | failed_set)

            missing_baseline = sorted(BASELINE_TEST_NAMES - (passed_set | failed_set))
            if missing_baseline:
                errors.append(f"Baseline visible tests removed or renamed: {missing_baseline[:5]}")

            vis_ok = (
                vis_proc.returncode == 0
                and len(failed_set) == 0
                and vis_total >= BASELINE_VISIBLE_TESTS
                and not missing_baseline
            )
            if not vis_ok:
                detail = ", ".join(sorted(failed_set)[:6])
                if snippets:
                    detail = f"{detail} ({snippets[0][:180]})" if detail else snippets[0][:240]
                errors.append(f"Visible race test suite failed ({vis_passed}/{vis_total}): {detail}")

        # 3. Count newly added tests via git diff
        new_tests_added = _count_new_tests_via_git(workspace, vis_total)
        if new_tests_added < MIN_NEW_TESTS:
            errors.append(f"Expected >= {MIN_NEW_TESTS} newly added tests, found {new_tests_added}")

        # 4. Hidden anti-tamper contract & race tests (always cleaned up in finally)
        hid_ok = False
        hidden_path = sandbox / "oracle_hidden_contract_test.go"
        try:
            hidden_path.write_text(HIDDEN_CONTRACT_TEST, encoding="utf-8")
            hid_proc = subprocess.run(
                ["go", "test", "-race", "-count=1", "-v", "-json", "-run", "^TestHidden", "."],
                cwd=sandbox,
                capture_output=True,
                text=True,
                timeout=180,
            )
            h_passed_set, h_failed_set, h_snippets = _parse_go_test_json(hid_proc.stdout)
            hid_passed = len(h_passed_set)
            observed_hid_total = len(h_passed_set | h_failed_set)
            hid_total = observed_hid_total if observed_hid_total > 0 else EXPECTED_HIDDEN_TESTS
            hid_ok = (
                hid_proc.returncode == 0
                and len(h_failed_set) == 0
                and hid_passed >= EXPECTED_HIDDEN_TESTS
            )
            if not hid_ok:
                detail = ", ".join(sorted(h_failed_set)[:6])
                if not detail:
                    detail = (hid_proc.stderr or (h_snippets[0] if h_snippets else hid_proc.stdout)).strip()[:240]
                errors.append(f"Hidden contract tests failed ({hid_passed}/{hid_total}): {detail}")
        finally:
            hidden_path.unlink(missing_ok=True)

        # 5. Static analysis / zero-warning go vet gate (run after hidden test cleanup)
        lint_ok, lint_warnings, lint_errs = _run_go_vet(sandbox)
        if not lint_ok:
            errors.extend(lint_errs or [f"go vet reported {lint_warnings} warning(s)"])

    passed = (
        compiler_ok
        and vis_ok
        and hid_ok
        and lint_ok
        and lint_warnings == 0
        and new_tests_added >= MIN_NEW_TESTS
    )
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
