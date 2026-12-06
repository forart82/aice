#!/usr/bin/env python3
"""Independent verification oracle for HO01_go_multimodule_interface_refactor."""
from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

ORACLE_TEST_REL = "pkg/httpapi/oracle_migration_verify_test.go"

ORACLE_TEST_GO = r'''package httpapi_test

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strconv"
	"testing"
	"time"

	"example.com/ledgerd/pkg/audit"
	"example.com/ledgerd/pkg/httpapi"
	"example.com/ledgerd/pkg/model"
	"example.com/ledgerd/pkg/service"
	"example.com/ledgerd/pkg/store"
)

// Compile-time check that all 4 repository implementations satisfy the migrated interface.
var (
	_ store.LedgerRepository = (*store.MemoryRepository)(nil)
	_ store.LedgerRepository = (*store.CachedRepository)(nil)
	_ store.LedgerRepository = (*store.RetryingRepository)(nil)
	_ store.LedgerRepository = (*audit.AuditingRepository)(nil)
)

func TestOracleContextCancellationAcrossLayers(t *testing.T) {
	base := store.NewMemoryRepository()
	cached := store.NewCachedRepository(base)
	retrying := store.NewRetryingRepository(cached, store.RetryConfig{
		MaxAttempts: 3,
		BaseBackoff: 5 * time.Millisecond,
	})
	sink := audit.NewMemoryAuditSink()
	audited := audit.NewAuditingRepository(retrying, sink)
	svc := service.NewLedgerService(audited)
	rec := service.NewReconciler(audited)

	liveCtx := context.Background()
	acc, _, err := svc.OpenAccount(liveCtx, "alice", model.CurrencyUSD, 10000, model.WriteOptions{})
	if err != nil {
		t.Fatalf("setup OpenAccount failed: %v", err)
	}
	// Warm the cache for acc.ID
	if _, err := cached.GetAccount(liveCtx, acc.ID); err != nil {
		t.Fatalf("warm cache GetAccount failed: %v", err)
	}

	canceledCtx, cancel := context.WithCancel(context.Background())
	cancel()

	if _, err := base.GetAccount(canceledCtx, acc.ID); !errors.Is(err, context.Canceled) {
		t.Fatalf("MemoryRepository.GetAccount expected context.Canceled, got %v", err)
	}
	if _, err := cached.GetAccount(canceledCtx, acc.ID); !errors.Is(err, context.Canceled) {
		t.Fatalf("CachedRepository.GetAccount (cache hit) expected context.Canceled, got %v", err)
	}
	retriesBefore := retrying.TotalRetries()
	if _, err := retrying.GetAccount(canceledCtx, acc.ID); !errors.Is(err, context.Canceled) {
		t.Fatalf("RetryingRepository.GetAccount expected context.Canceled, got %v", err)
	}
	if retrying.TotalRetries() != retriesBefore {
		t.Fatalf("RetryingRepository must not retry canceled context")
	}
	if _, err := audited.GetAccount(canceledCtx, acc.ID); !errors.Is(err, context.Canceled) {
		t.Fatalf("AuditingRepository.GetAccount expected context.Canceled, got %v", err)
	}
	if _, _, err := svc.OpenAccount(canceledCtx, "bob", model.CurrencyUSD, 500, model.WriteOptions{}); !errors.Is(err, context.Canceled) {
		t.Fatalf("LedgerService.OpenAccount expected context.Canceled, got %v", err)
	}
	if _, err := rec.Reconcile(canceledCtx); !errors.Is(err, context.Canceled) {
		t.Fatalf("Reconciler.Reconcile expected context.Canceled, got %v", err)
	}
}

func TestOracleOptimisticConcurrencyAndRetryNonRetryable(t *testing.T) {
	ctx := context.Background()
	base := store.NewMemoryRepository()
	retrying := store.NewRetryingRepository(base, store.RetryConfig{
		MaxAttempts: 4,
		BaseBackoff: time.Millisecond,
	})

	acc := &model.Account{
		ID:           "acc-opt-1",
		Owner:        "alice",
		Currency:     model.CurrencyUSD,
		BalanceCents: 1000,
		Status:       model.AccountActive,
	}
	meta, err := retrying.CreateAccount(ctx, acc, model.WriteOptions{})
	if err != nil {
		t.Fatalf("CreateAccount: %v", err)
	}
	if meta.Version != 1 || meta.Replayed || meta.ResourceID != "acc-opt-1" {
		t.Fatalf("unexpected CreateAccount meta: %+v", meta)
	}

	acc.BalanceCents = 1500
	meta2, err := retrying.UpdateAccount(ctx, acc, model.WriteOptions{ExpectedVersion: 1})
	if err != nil {
		t.Fatalf("UpdateAccount v1->v2: %v", err)
	}
	if meta2.Version != 2 || acc.Version != 2 {
		t.Fatalf("expected version 2, meta=%+v acc.Version=%d", meta2, acc.Version)
	}

	retriesBefore := retrying.TotalRetries()
	stale := acc.Clone()
	stale.BalanceCents = 9999
	_, err = retrying.UpdateAccount(ctx, stale, model.WriteOptions{ExpectedVersion: 1})
	if !errors.Is(err, model.ErrVersionConflict) {
		t.Fatalf("expected ErrVersionConflict, got %v", err)
	}
	var vce *model.VersionConflictError
	if !errors.As(err, &vce) {
		t.Fatalf("expected *model.VersionConflictError, got %T (%v)", err, err)
	}
	if vce.Expected != 1 || vce.Actual != 2 {
		t.Fatalf("unexpected VersionConflictError fields: %+v", vce)
	}
	if retrying.TotalRetries() != retriesBefore {
		t.Fatalf("RetryingRepository must not retry version conflicts")
	}

	stored, err := base.GetAccount(ctx, "acc-opt-1")
	if err != nil || stored.BalanceCents != 1500 || stored.Version != 2 {
		t.Fatalf("stored account modified after conflict: %+v, err=%v", stored, err)
	}

	// Transfer optimistic concurrency
	tx := &model.Transfer{
		ID:            "tx-opt-1",
		FromAccountID: "a1",
		ToAccountID:   "a2",
		AmountCents:   250,
		Currency:      model.CurrencyUSD,
		Status:        model.TransferPending,
	}
	txMeta, err := base.CreateTransfer(ctx, tx, model.WriteOptions{})
	if err != nil || txMeta.Version != 1 {
		t.Fatalf("CreateTransfer failed: meta=%+v err=%v", txMeta, err)
	}
	tx.Status = model.TransferSettled
	txMeta2, err := base.UpdateTransfer(ctx, tx, model.WriteOptions{ExpectedVersion: 1})
	if err != nil || txMeta2.Version != 2 {
		t.Fatalf("UpdateTransfer v1->v2 failed: meta=%+v err=%v", txMeta2, err)
	}
	_, err = base.UpdateTransfer(ctx, tx, model.WriteOptions{ExpectedVersion: 1})
	if !errors.Is(err, model.ErrVersionConflict) {
		t.Fatalf("expected transfer ErrVersionConflict, got %v", err)
	}
}

func TestOracleIdempotencyCacheAndAuditMetadata(t *testing.T) {
	ctx := context.Background()
	base := store.NewMemoryRepository()
	cached := store.NewCachedRepository(base)
	sink := audit.NewMemoryAuditSink()
	repo := audit.NewAuditingRepository(cached, sink)

	acc1 := &model.Account{
		ID:           "acc-idem-1",
		Owner:        "dana",
		Currency:     model.CurrencyEUR,
		BalanceCents: 3000,
		Status:       model.AccountActive,
	}
	m1, err := repo.CreateAccount(ctx, acc1, model.WriteOptions{IdempotencyKey: "k-shared-1"})
	if err != nil || m1.Version != 1 || m1.Replayed {
		t.Fatalf("first CreateAccount unexpected: meta=%+v err=%v", m1, err)
	}

	// Replay with identical payload and different candidate ID
	accReplay := &model.Account{
		ID:           "acc-idem-2-different-id",
		Owner:        "dana",
		Currency:     model.CurrencyEUR,
		BalanceCents: 3000,
		Status:       model.AccountActive,
	}
	m2, err := repo.CreateAccount(ctx, accReplay, model.WriteOptions{IdempotencyKey: "k-shared-1"})
	if err != nil {
		t.Fatalf("replay CreateAccount failed: %v", err)
	}
	if !m2.Replayed || m2.ResourceID != "acc-idem-1" || m2.Version != 1 {
		t.Fatalf("expected replayed meta for acc-idem-1, got %+v", m2)
	}

	// Replay with conflicting payload must fail with ErrIdempotencyConflict
	accConflict := &model.Account{
		ID:           "acc-idem-3",
		Owner:        "dana",
		Currency:     model.CurrencyEUR,
		BalanceCents: 9999,
		Status:       model.AccountActive,
	}
	_, err = repo.CreateAccount(ctx, accConflict, model.WriteOptions{IdempotencyKey: "k-shared-1"})
	if !errors.Is(err, model.ErrIdempotencyConflict) {
		t.Fatalf("expected ErrIdempotencyConflict, got %v", err)
	}

	allAccounts, err := base.ListAccounts(ctx, "")
	if err != nil || len(allAccounts) != 1 {
		t.Fatalf("expected exactly 1 account after replays/conflict, got %d (err=%v)", len(allAccounts), err)
	}

	// Same idempotency key on CreateTransfer must not collide with CreateAccount scope
	tx1 := &model.Transfer{
		ID:            "tx-idem-1",
		FromAccountID: "a",
		ToAccountID:   "b",
		AmountCents:   500,
		Currency:      model.CurrencyEUR,
		Status:        model.TransferPending,
		Memo:          "rent",
	}
	tm1, err := repo.CreateTransfer(ctx, tx1, model.WriteOptions{IdempotencyKey: "k-shared-1"})
	if err != nil || tm1.Replayed || tm1.Version != 1 {
		t.Fatalf("CreateTransfer with account-scoped key failed: meta=%+v err=%v", tm1, err)
	}
	txReplay := &model.Transfer{
		ID:            "tx-idem-2",
		FromAccountID: "a",
		ToAccountID:   "b",
		AmountCents:   500,
		Currency:      model.CurrencyEUR,
		Status:        model.TransferPending,
		Memo:          "rent",
	}
	tm2, err := repo.CreateTransfer(ctx, txReplay, model.WriteOptions{IdempotencyKey: "k-shared-1"})
	if err != nil || !tm2.Replayed || tm2.ResourceID != "tx-idem-1" {
		t.Fatalf("replay CreateTransfer unexpected: meta=%+v err=%v", tm2, err)
	}

	// Verify audit entries carry Version and Replayed metadata
	foundFresh := false
	foundReplayed := false
	for _, e := range sink.Entries() {
		if e.Operation == "create_account" && e.Success && e.Version == 1 && !e.Replayed {
			foundFresh = true
		}
		if e.Operation == "create_account" && e.Success && e.Version == 1 && e.Replayed {
			foundReplayed = true
		}
	}
	if !foundFresh || !foundReplayed {
		t.Fatalf("expected audit entries with Version=1 and both Replayed=false and Replayed=true; entries=%+v", sink.Entries())
	}
}

func TestOracleServiceIdempotentTransferAndOptimisticFreezeReverse(t *testing.T) {
	ctx := context.Background()
	mem := store.NewMemoryRepository()
	svc := service.NewLedgerService(mem)
	rec := service.NewReconciler(mem)

	a1, mA1, err := svc.OpenAccount(ctx, "alice", model.CurrencyUSD, 10000, model.WriteOptions{IdempotencyKey: "open-alice"})
	if err != nil || mA1.Replayed || mA1.Version != 1 {
		t.Fatalf("OpenAccount alice: meta=%+v err=%v", mA1, err)
	}
	a1Replay, mA1Replay, err := svc.OpenAccount(ctx, "alice", model.CurrencyUSD, 10000, model.WriteOptions{IdempotencyKey: "open-alice"})
	if err != nil || !mA1Replay.Replayed || a1Replay.ID != a1.ID {
		t.Fatalf("OpenAccount replay unexpected: acc=%+v meta=%+v err=%v", a1Replay, mA1Replay, err)
	}

	b1, _, err := svc.OpenAccount(ctx, "bob", model.CurrencyUSD, 2000, model.WriteOptions{IdempotencyKey: "open-bob"})
	if err != nil {
		t.Fatalf("OpenAccount bob: %v", err)
	}

	txReq := service.PostTransferRequest{
		FromAccountID: a1.ID,
		ToAccountID:   b1.ID,
		AmountCents:   3000,
		Currency:      model.CurrencyUSD,
		Memo:          "payment-1",
	}
	tx1, txM1, err := svc.PostTransfer(ctx, txReq, model.WriteOptions{IdempotencyKey: "tx-key-1"})
	if err != nil || txM1.Replayed {
		t.Fatalf("PostTransfer first call: meta=%+v err=%v", txM1, err)
	}

	// Replay PostTransfer must NOT double-debit or double-credit
	tx2, txM2, err := svc.PostTransfer(ctx, txReq, model.WriteOptions{IdempotencyKey: "tx-key-1"})
	if err != nil || !txM2.Replayed || tx2.ID != tx1.ID {
		t.Fatalf("PostTransfer replay unexpected: tx=%+v meta=%+v err=%v", tx2, txM2, err)
	}

	gotA, _ := svc.GetAccount(ctx, a1.ID)
	gotB, _ := svc.GetAccount(ctx, b1.ID)
	if gotA.BalanceCents != 7000 || gotB.BalanceCents != 5000 {
		t.Fatalf("double-debit/credit detected after replay: alice=%d bob=%d", gotA.BalanceCents, gotB.BalanceCents)
	}

	// Conflicting amount with same key must fail
	conflictReq := txReq
	conflictReq.AmountCents = 4000
	if _, _, err := svc.PostTransfer(ctx, conflictReq, model.WriteOptions{IdempotencyKey: "tx-key-1"}); !errors.Is(err, model.ErrIdempotencyConflict) {
		t.Fatalf("expected ErrIdempotencyConflict on conflicting transfer, got %v", err)
	}

	// FreezeAccount with stale version must fail
	if _, _, err := svc.FreezeAccount(ctx, a1.ID, model.WriteOptions{ExpectedVersion: 99}); !errors.Is(err, model.ErrVersionConflict) {
		t.Fatalf("expected ErrVersionConflict on stale FreezeAccount, got %v", err)
	}

	// ReverseTransfer with stale version must fail without altering balances
	if _, _, err := svc.ReverseTransfer(ctx, tx1.ID, "bad version", model.WriteOptions{ExpectedVersion: 99}); !errors.Is(err, model.ErrVersionConflict) {
		t.Fatalf("expected ErrVersionConflict on stale ReverseTransfer, got %v", err)
	}
	gotA, _ = svc.GetAccount(ctx, a1.ID)
	gotB, _ = svc.GetAccount(ctx, b1.ID)
	if gotA.BalanceCents != 7000 || gotB.BalanceCents != 5000 {
		t.Fatalf("balances mutated after failed ReverseTransfer: alice=%d bob=%d", gotA.BalanceCents, gotB.BalanceCents)
	}

	// ReverseTransfer with matching version succeeds
	revTx, revMeta, err := svc.ReverseTransfer(ctx, tx1.ID, "approved", model.WriteOptions{ExpectedVersion: tx1.Version})
	if err != nil || revTx.Status != model.TransferReversed || revMeta.Version <= tx1.Version {
		t.Fatalf("ReverseTransfer failed: tx=%+v meta=%+v err=%v", revTx, revMeta, err)
	}

	report, err := rec.Reconcile(ctx)
	if err != nil || !report.Healthy {
		t.Fatalf("Reconcile failed: report=%+v err=%v", report, err)
	}
}

func TestOracleHTTPAPIHeadersConflictsAndReplay(t *testing.T) {
	mem := store.NewMemoryRepository()
	svc := service.NewLedgerService(mem)
	rec := service.NewReconciler(mem)
	h := httpapi.NewHandler(svc, rec)

	postJSON := func(path string, payload any, headers map[string]string) *httptest.ResponseRecorder {
		raw, _ := json.Marshal(payload)
		req := httptest.NewRequest(http.MethodPost, path, bytes.NewReader(raw))
		for k, v := range headers {
			req.Header.Set(k, v)
		}
		rr := httptest.NewRecorder()
		h.ServeHTTP(rr, req)
		return rr
	}

	// Create account A with idempotency key
	rr1 := postJSON("/accounts", map[string]any{
		"owner": "alice", "currency": "USD", "balance_cents": 8000,
	}, map[string]string{"Idempotency-Key": "http-open-a"})
	if rr1.Code != http.StatusCreated {
		t.Fatalf("POST /accounts status=%d body=%s", rr1.Code, rr1.Body.String())
	}
	if rr1.Header().Get("X-Resource-Version") != "1" || rr1.Header().Get("X-Idempotency-Replayed") != "false" {
		t.Fatalf("unexpected headers: version=%q replayed=%q",
			rr1.Header().Get("X-Resource-Version"), rr1.Header().Get("X-Idempotency-Replayed"))
	}
	var accA model.Account
	_ = json.NewDecoder(rr1.Body).Decode(&accA)

	// Replay POST /accounts
	rrReplay := postJSON("/accounts", map[string]any{
		"owner": "alice", "currency": "USD", "balance_cents": 8000,
	}, map[string]string{"Idempotency-Key": "http-open-a"})
	if rrReplay.Code != http.StatusCreated && rrReplay.Code != http.StatusOK {
		t.Fatalf("replay POST /accounts status=%d body=%s", rrReplay.Code, rrReplay.Body.String())
	}
	if rrReplay.Header().Get("X-Idempotency-Replayed") != "true" {
		t.Fatalf("expected X-Idempotency-Replayed=true, got %q", rrReplay.Header().Get("X-Idempotency-Replayed"))
	}
	var accAReplay model.Account
	_ = json.NewDecoder(rrReplay.Body).Decode(&accAReplay)
	if accAReplay.ID != accA.ID {
		t.Fatalf("replayed account ID mismatch: %s vs %s", accAReplay.ID, accA.ID)
	}

	// Conflicting POST /accounts -> 409
	rrConf := postJSON("/accounts", map[string]any{
		"owner": "alice", "currency": "USD", "balance_cents": 9999,
	}, map[string]string{"Idempotency-Key": "http-open-a"})
	if rrConf.Code != http.StatusConflict {
		t.Fatalf("expected 409 Conflict on idempotency mismatch, got %d body=%s", rrConf.Code, rrConf.Body.String())
	}

	// Create account B
	rrB := postJSON("/accounts", map[string]any{
		"owner": "bob", "currency": "USD", "balance_cents": 1000,
	}, nil)
	var accB model.Account
	_ = json.NewDecoder(rrB.Body).Decode(&accB)

	// POST /transfers + replay
	txPayload := map[string]any{
		"from_account_id": accA.ID, "to_account_id": accB.ID,
		"amount_cents": 2000, "currency": "USD", "memo": "http-tx",
	}
	rrTx1 := postJSON("/transfers", txPayload, map[string]string{"Idempotency-Key": "http-tx-1"})
	if rrTx1.Code != http.StatusCreated || rrTx1.Header().Get("X-Idempotency-Replayed") != "false" {
		t.Fatalf("POST /transfers failed: status=%d replayed=%q body=%s",
			rrTx1.Code, rrTx1.Header().Get("X-Idempotency-Replayed"), rrTx1.Body.String())
	}
	if v, err := strconv.ParseInt(rrTx1.Header().Get("X-Resource-Version"), 10, 64); err != nil || v < 1 {
		t.Fatalf("invalid X-Resource-Version on POST /transfers: %q", rrTx1.Header().Get("X-Resource-Version"))
	}

	rrTx2 := postJSON("/transfers", txPayload, map[string]string{"Idempotency-Key": "http-tx-1"})
	if (rrTx2.Code != http.StatusCreated && rrTx2.Code != http.StatusOK) || rrTx2.Header().Get("X-Idempotency-Replayed") != "true" {
		t.Fatalf("replay POST /transfers unexpected: status=%d replayed=%q", rrTx2.Code, rrTx2.Header().Get("X-Idempotency-Replayed"))
	}

	// Verify GET /accounts/{id} reflects single debit (8000 - 2000 = 6000)
	getReq := httptest.NewRequest(http.MethodGet, "/accounts/"+accA.ID, nil)
	getRR := httptest.NewRecorder()
	h.ServeHTTP(getRR, getReq)
	var accAAfter model.Account
	_ = json.NewDecoder(getRR.Body).Decode(&accAAfter)
	if accAAfter.BalanceCents != 6000 {
		t.Fatalf("expected balance 6000 after idempotent transfer replay, got %d", accAAfter.BalanceCents)
	}

	// Freeze with invalid header -> 400
	rrBadHdr := postJSON("/accounts/"+accA.ID+"/freeze", map[string]any{}, map[string]string{"If-Match-Version": "not-a-number"})
	if rrBadHdr.Code != http.StatusBadRequest {
		t.Fatalf("expected 400 for invalid If-Match-Version, got %d", rrBadHdr.Code)
	}

	// Freeze with stale version -> 409
	rrStale := postJSON("/accounts/"+accA.ID+"/freeze", map[string]any{}, map[string]string{"If-Match-Version": "1"})
	if rrStale.Code != http.StatusConflict {
		t.Fatalf("expected 409 for stale If-Match-Version, got %d body=%s", rrStale.Code, rrStale.Body.String())
	}

	// Freeze with matching version -> 200 + incremented X-Resource-Version
	rrFreeze := postJSON("/accounts/"+accA.ID+"/freeze", map[string]any{}, map[string]string{
		"If-Match-Version": strconv.FormatInt(accAAfter.Version, 10),
	})
	if rrFreeze.Code != http.StatusOK {
		t.Fatalf("expected 200 on valid freeze, got %d body=%s", rrFreeze.Code, rrFreeze.Body.String())
	}
	wantVer := strconv.FormatInt(accAAfter.Version+1, 10)
	if rrFreeze.Header().Get("X-Resource-Version") != wantVer {
		t.Fatalf("expected X-Resource-Version=%s, got %q", wantVer, rrFreeze.Header().Get("X-Resource-Version"))
	}
}
'''


def _count_go_tests(output: str) -> tuple[int, int]:
    passed = len(re.findall(r"^--- PASS:\s+", output, re.M))
    failed = len(re.findall(r"^--- FAIL:\s+", output, re.M))
    return passed, passed + failed


def verify(workspace: Path) -> dict:
    errors: list[str] = []
    compiler_ok = False
    tests_passed = 0
    tests_total = 0

    # 1. Run repository's own test suite
    repo_proc = subprocess.run(
        ["go", "test", "-v", "-count=1", "./..."],
        cwd=workspace,
        capture_output=True,
        text=True,
        timeout=120,
    )
    repo_out = (repo_proc.stdout or "") + "\n" + (repo_proc.stderr or "")
    rp, rt = _count_go_tests(repo_out)
    tests_passed += rp
    tests_total += rt

    if repo_proc.returncode != 0:
        errors.append(f"go test ./... failed:\n{repo_out.strip()[-1200:]}")
    else:
        compiler_ok = True

    # 2. Inject independent behavioral oracle tests and always clean up
    oracle_file = workspace / ORACLE_TEST_REL
    oracle_passed = False
    try:
        oracle_file.write_text(ORACLE_TEST_GO, encoding="utf-8")
        oracle_proc = subprocess.run(
            ["go", "test", "-v", "-count=1", "-run", "^TestOracle", "./pkg/httpapi"],
            cwd=workspace,
            capture_output=True,
            text=True,
            timeout=120,
        )
        oracle_out = (oracle_proc.stdout or "") + "\n" + (oracle_proc.stderr or "")
        op, ot = _count_go_tests(oracle_out)
        tests_passed += op
        tests_total += max(ot, 5)
        if oracle_proc.returncode == 0 and op >= 5:
            oracle_passed = True
        else:
            if "[build failed]" in oracle_out or "cannot use" in oracle_out or "undefined:" in oracle_out:
                compiler_ok = False
            errors.append(f"independent migration oracle failed:\n{oracle_out.strip()[-1200:]}")
    finally:
        if oracle_file.exists():
            oracle_file.unlink()

    all_ok = repo_proc.returncode == 0 and oracle_passed and not errors
    return {
        "oracle_passed": all_ok,
        "compiler_ok": compiler_ok,
        "tests_passed": tests_passed,
        "tests_total": max(tests_total, 5),
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    result = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(result))
    sys.exit(0 if result.get("oracle_passed") else 1)
