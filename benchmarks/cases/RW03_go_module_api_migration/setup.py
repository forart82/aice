#!/usr/bin/env python3
"""Materializes a realistic 4-package Go module (>130L files) for RW03 interface migration."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def _w(root: Path, rel: str, txt: str) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(txt, encoding="utf-8")


def setup(ws: Path) -> None:
    ws.mkdir(parents=True, exist_ok=True)
    _w(ws, "go.mod", "module example.com/kvsvc\n\ngo 1.22\n")

    store_pad = "\n".join(
        f"func KeyPrefix{i}(id string) string {{ return \"p{i}:\" + id }}\n"
        for i in range(1, 55)
    )
    _w(ws, "pkg/store/store.go", f"""package store

import (
\t"context"
\t"errors"
\t"sync"
)

var ErrNotFound = errors.New("key not found")

type Store interface {{
\tGet(ctx context.Context, key string) ([]byte, error)
\tPut(ctx context.Context, key string, val []byte, ttlSeconds int) error
\tDelete(ctx context.Context, key string) error
}}

type entry struct {{
\tval        []byte
\tttlSeconds int
}}

type MemoryStore struct {{
\tmu   sync.RWMutex
\tdata map[string]entry
}}

func NewMemoryStore() *MemoryStore {{
\treturn &MemoryStore{{data: make(map[string]entry)}}
}}

func (m *MemoryStore) Get(_ context.Context, key string) ([]byte, error) {{
\tm.mu.RLock()
\tdefer m.mu.RUnlock()
\te, ok := m.data[key]
\tif !ok {{
\t\treturn nil, ErrNotFound
\t}}
\tcp := make([]byte, len(e.val))
\tcopy(cp, e.val)
\treturn cp, nil
}}

func (m *MemoryStore) Put(_ context.Context, key string, val []byte, ttlSeconds int) error {{
\tm.mu.Lock()
\tdefer m.mu.Unlock()
\tcp := make([]byte, len(val))
\tcopy(cp, val)
\tm.data[key] = entry{{val: cp, ttlSeconds: ttlSeconds}}
\treturn nil
}}

func (m *MemoryStore) Delete(_ context.Context, key string) error {{
\tm.mu.Lock()
\tdefer m.mu.Unlock()
\tdelete(m.data, key)
\treturn nil
}}

{store_pad}
""")

    cache_pad = "\n".join(
        f"func CacheBucket{i}(n int) int {{ return n % {i + 7} }}\n"
        for i in range(1, 55)
    )
    _w(ws, "pkg/cache/cache.go", f"""package cache

import (
\t"context"
\t"sync"

\t"example.com/kvsvc/pkg/store"
)

type CachedStore struct {{
\tinner store.Store
\tmu    sync.RWMutex
\thits  map[string][]byte
}}

func NewCachedStore(inner store.Store) *CachedStore {{
\treturn &CachedStore{{inner: inner, hits: make(map[string][]byte)}}
}}

func (c *CachedStore) Get(ctx context.Context, key string) ([]byte, error) {{
\tc.mu.RLock()
\tif v, ok := c.hits[key]; ok {{
\t\tc.mu.RUnlock()
\t\treturn v, nil
\t}}
\tc.mu.RUnlock()
\tv, err := c.inner.Get(ctx, key)
\tif err == nil {{
\t\tc.mu.Lock()
\t\tc.hits[key] = v
\t\tc.mu.Unlock()
\t}}
\treturn v, err
}}

func (c *CachedStore) Put(ctx context.Context, key string, val []byte, ttlSeconds int) error {{
\tif err := c.inner.Put(ctx, key, val, ttlSeconds); err != nil {{
\t\treturn err
\t}}
\tc.mu.Lock()
\tc.hits[key] = append([]byte(nil), val...)
\tc.mu.Unlock()
\treturn nil
}}

func (c *CachedStore) Delete(ctx context.Context, key string) error {{
\tc.mu.Lock()
\tdelete(c.hits, key)
\tc.mu.Unlock()
\treturn c.inner.Delete(ctx, key)
}}

{cache_pad}
""")

    audit_pad = "\n".join(
        f"func AuditCode{i}() string {{ return \"AUD-{i:03}\" }}\n"
        for i in range(1, 55)
    )
    _w(ws, "pkg/audit/audit.go", f"""package audit

import (
\t"context"
\t"sync"

\t"example.com/kvsvc/pkg/store"
)

type Event struct {{
\tAction string
\tKey    string
}}

type AuditedStore struct {{
\tinner  store.Store
\tmu     sync.Mutex
\tevents []Event
}}

func NewAuditedStore(inner store.Store) *AuditedStore {{
\treturn &AuditedStore{{inner: inner}}
}}

func (a *AuditedStore) Get(ctx context.Context, key string) ([]byte, error) {{
\treturn a.inner.Get(ctx, key)
}}

func (a *AuditedStore) Put(ctx context.Context, key string, val []byte, ttlSeconds int) error {{
\tif err := a.inner.Put(ctx, key, val, ttlSeconds); err != nil {{
\t\treturn err
\t}}
\ta.mu.Lock()
\ta.events = append(a.events, Event{{Action: "PUT", Key: key}})
\ta.mu.Unlock()
\treturn nil
}}

func (a *AuditedStore) Delete(ctx context.Context, key string) error {{
\tif err := a.inner.Delete(ctx, key); err != nil {{
\t\treturn err
\t}}
\ta.mu.Lock()
\ta.events = append(a.events, Event{{Action: "DELETE", Key: key}})
\ta.mu.Unlock()
\treturn nil
}}

func (a *AuditedStore) Events() []Event {{
\ta.mu.Lock()
\tdefer a.mu.Unlock()
\tout := make([]Event, len(a.events))
\tcopy(out, a.events)
\treturn out
}}

{audit_pad}
""")

    _w(ws, "pkg/service/profile.go", """package service

import (
	"context"

	"example.com/kvsvc/pkg/store"
)

type ProfileService struct {
	st store.Store
}

func NewProfileService(st store.Store) *ProfileService {
	return &ProfileService{st: st}
}

func (s *ProfileService) SaveProfile(ctx context.Context, id string, payload []byte) error {
	return s.st.Put(ctx, "profile:"+id, payload, 3600)
}

func (s *ProfileService) LoadProfile(ctx context.Context, id string) ([]byte, error) {
	return s.st.Get(ctx, "profile:"+id)
}
""")

    _w(ws, "pkg/service/profile_test.go", """package service

import (
	"context"
	"testing"

	"example.com/kvsvc/pkg/audit"
	"example.com/kvsvc/pkg/cache"
	"example.com/kvsvc/pkg/store"
)

func TestSaveAndLoadProfile(t *testing.T) {
	mem := store.NewMemoryStore()
	aud := audit.NewAuditedStore(mem)
	cached := cache.NewCachedStore(aud)
	svc := NewProfileService(cached)

	ctx := context.Background()
	if err := svc.SaveProfile(ctx, "u1", []byte(`{"name":"ada"}`)); err != nil {
		t.Fatalf("SaveProfile failed: %v", err)
	}
	got, err := svc.LoadProfile(ctx, "u1")
	if err != nil || string(got) != `{"name":"ada"}` {
		t.Fatalf("LoadProfile unexpected: %q, %v", got, err)
	}
	if len(aud.Events()) != 1 {
		t.Fatalf("expected 1 audit event, got %d", len(aud.Events()))
	}
}
""")

    subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=ws, check=True)
    subprocess.run(["git", "add", "."], cwd=ws, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial go kvsvc"], cwd=ws, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
