#!/usr/bin/env python3
"""Independent verification oracle for RW03: runs go test + hidden contract test."""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

HIDDEN_GO_TEST = """package service

import (
	"context"
	"errors"
	"reflect"
	"testing"

	"example.com/kvsvc/pkg/audit"
	"example.com/kvsvc/pkg/cache"
	"example.com/kvsvc/pkg/store"
)

func TestOracleContractPutOptions(t *testing.T) {
	mem := store.NewMemoryStore()
	aud := audit.NewAuditedStore(mem)
	cached := cache.NewCachedStore(aud)
	svc := NewProfileService(cached)
	ctx := context.Background()

	if err := svc.CreateProfile(ctx, "p1", []byte("v1")); err != nil {
		t.Fatalf("first CreateProfile failed: %v", err)
	}
	if err := svc.CreateProfile(ctx, "p1", []byte("v2")); !errors.Is(err, store.ErrKeyExists) {
		t.Fatalf("expected ErrKeyExists on duplicate CreateProfile, got %v", err)
	}
	got, err := svc.LoadProfile(ctx, "p1")
	if err != nil || string(got) != "v1" {
		t.Fatalf("expected v1 preserved after ErrKeyExists, got %q (%v)", got, err)
	}
	if len(aud.Events()) != 1 {
		t.Fatalf("failed CreateProfile must not record audit event; got %d", len(aud.Events()))
	}
	tags := mem.Tags("profile:p1")
	if !reflect.DeepEqual(tags, []string{"profile", "created"}) {
		t.Fatalf("unexpected tags: %v", tags)
	}
	if err := svc.SaveProfile(ctx, "p1", []byte("v3")); err != nil {
		t.Fatalf("SaveProfile overwrite failed: %v", err)
	}
	got2, err := svc.LoadProfile(ctx, "p1")
	if err != nil || string(got2) != "v3" {
		t.Fatalf("expected v3 after SaveProfile, got %q (%v)", got2, err)
	}
}
"""


def verify(ws: Path) -> dict:
    errors: list[str] = []
    r_base = subprocess.run(["go", "test", "./..."], cwd=ws, capture_output=True, text=True, timeout=120)
    if r_base.returncode != 0:
        return {
            "oracle_passed": False,
            "compiler_ok": False,
            "tests_passed": 0,
            "tests_total": 2,
            "rollback_ok": True,
            "silent_corruptions": 0,
            "passthrough_count": 0,
            "errors": [f"go test failed: {(r_base.stderr or r_base.stdout)[-400:]}"],
        }

    hidden = ws / "pkg" / "service" / "oracle_contract_test.go"
    hidden_ok = False
    try:
        hidden.write_text(HIDDEN_GO_TEST, encoding="utf-8")
        r_hid = subprocess.run(
            ["go", "test", "-run", "TestOracleContractPutOptions", "./pkg/service"],
            cwd=ws,
            capture_output=True,
            text=True,
            timeout=120,
        )
        hidden_ok = r_hid.returncode == 0
        if not hidden_ok:
            errors.append(f"Hidden Go contract test failed: {(r_hid.stderr or r_hid.stdout)[-400:]}")
    finally:
        if hidden.exists():
            hidden.unlink()

    ok = not errors and hidden_ok
    return {
        "oracle_passed": ok,
        "compiler_ok": True,
        "tests_passed": 1 + (1 if hidden_ok else 0),
        "tests_total": 2,
        "rollback_ok": True,
        "silent_corruptions": 0,
        "passthrough_count": 0,
        "errors": errors,
    }


if __name__ == "__main__":
    res = verify(Path(sys.argv[1]).resolve())
    print(json.dumps(res))
    sys.exit(0 if res["oracle_passed"] else 1)
