#!/usr/bin/env python3
"""Materializes a realistic multi-language repo for Tier A A03 verification."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

GO_STORE = '''package store

import (
	"context"
	"errors"
	"fmt"
	"sync"
)

var (
	ErrNotFound = errors.New("record not found")
	ErrConflict = errors.New("version conflict")
	ErrInvalid  = errors.New("invalid payload")
)

type Record struct {
	ID      string
	Tenant  string
	Amount  int64
	Version int64
}

type MemoryStore struct {
	mu      sync.RWMutex
	records map[string]Record
}

func NewMemoryStore() *MemoryStore {
	return &MemoryStore{records: make(map[string]Record)}
}

func (s *MemoryStore) Get(ctx context.Context, id string) (Record, error) {
	if err := ctx.Err(); err != nil {
		return Record{}, err
	}
	s.mu.RLock()
	defer s.mu.RUnlock()
	rec, ok := s.records[id]
	if !ok {
		return Record{}, fmt.Errorf("%w: %s", ErrNotFound, id)
	}
	return rec, nil
}

func (s *MemoryStore) Put(ctx context.Context, rec Record) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if rec.ID == "" {
		return ErrInvalid
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.records[rec.ID] = rec
	return nil
}

func (s *MemoryStore) Delete(ctx context.Context, id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	delete(s.records, id)
	return nil
}

func (s *MemoryStore) Count() int {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return len(s.records)
}

func (s *MemoryStore) Clear() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.records = make(map[string]Record)
}

func FormatID(tenant, key string) string { return tenant + ":" + key }
func IsValidAmount(v int64) bool         { return v >= 0 }
func NextVersion(v int64) int64          { return v + 1 }
func ClampLimit(n int) int               { if n <= 0 { return 10 }; if n > 500 { return 500 }; return n }
func ZeroRecord(id string) Record        { return Record{ID: id} }
func HasTenant(r Record) bool            { return r.Tenant != "" }
func SameVersion(a, b Record) bool       { return a.Version == b.Version }
func RecordKey(r Record) string          { return r.Tenant + "/" + r.ID }
func CloneRecord(r Record) Record        { return r }
func BumpAmount(r Record, d int64) Record { r.Amount += d; return r }
func MinAmount(a, b int64) int64         { if a < b { return a }; return b }
func MaxAmount(a, b int64) int64         { if a > b { return a }; return b }
func AbsAmount(v int64) int64            { if v < 0 { return -v }; return v }
func IsEmptyID(id string) bool           { return len(id) == 0 }
func DefaultTenant(t string) string      { if t == "" { return "default" }; return t }
func ScaleAmount(v, m int64) int64       { return v * m }
'''

RUST_LEDGER = '''use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub cents: i64,
    pub settled: bool,
}

#[derive(Debug, Default)]
pub struct Ledger {
    entries: HashMap<String, Entry>,
}

impl Ledger {
    pub fn new() -> Self {
        Self { entries: HashMap::new() }
    }

    pub fn insert(&mut self, id: &str, cents: i64) -> Result<(), &'static str> {
        if id.is_empty() {
            return Err("empty id");
        }
        self.entries.insert(
            id.to_string(),
            Entry { id: id.to_string(), cents, settled: false },
        );
        Ok(())
    }

    pub fn settle(&mut self, id: &str) -> bool {
        if let Some(e) = self.entries.get_mut(id) {
            e.settled = true;
            return true;
        }
        false
    }

    pub fn total_cents(&self) -> i64 {
        self.entries.values().map(|e| e.cents).sum()
    }
}
'''

CPP_RING = '''#include <cstddef>
#include <vector>

class RingCounter {
public:
    explicit RingCounter(std::size_t cap) : buf_(cap, 0), cap_(cap) {}

    void push(int val) {
        if (cap_ == 0) {
            return;
        }
        buf_[head_] = val;
        head_ = (head_ + 1) % cap_;
        if (size_ < cap_) {
            ++size_;
        }
    }

    int sum() const {
        int acc = 0;
        for (std::size_t i = 0; i < size_; ++i) {
            acc += buf_[i];
        }
        return acc;
    }

    std::size_t size() const { return size_; }

private:
    std::vector<int> buf_;
    std::size_t cap_ = 0;
    std::size_t head_ = 0;
    std::size_t size_ = 0;
};
'''

PY_DISPATCH = '''import unittest


def route_priority(priority: int, retries: int) -> str:
    if priority >= 10:
        return "critical"
    if retries > 3:
        return "dead_letter"
    return "standard"


class TestDispatch(unittest.TestCase):
    def test_critical(self) -> None:
        self.assertEqual(route_priority(10, 0), "critical")

    def test_standard(self) -> None:
        self.assertEqual(route_priority(1, 0), "standard")
'''

JS_QUEUE = '''export class PriorityQueue {
  constructor() {
    this.items = [];
  }

  push(item, priority = 0) {
    this.items.push({ item, priority });
    this.items.sort((a, b) => b.priority - a.priority);
  }

  pop() {
    const next = this.items.shift();
    return next ? next.item : null;
  }

  size() {
    return this.items.length;
  }
}
'''


def _big_module(idx: int) -> str:
    lines = [f"// Module {idx} domain helpers", f"export const MODULE_ID_{idx} = {idx};", ""]
    for j in range(1, 45):
        lines.append(f"export function computeMetric_{idx}_{j}(value, scale = 1) {{")
        lines.append(f"  const adjusted = Number(value) * Number(scale) + {idx * 100 + j};")
        lines.append(f"  return adjusted > 0 ? adjusted : 0;")
        lines.append("}")
        lines.append("")
    return "\n".join(lines)


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: setup.py <workspace>", file=sys.stderr)
        return 2
    ws = Path(sys.argv[1]).resolve()
    ws.mkdir(parents=True, exist_ok=True)
    files = {
        "aice.config.json": '{"enabled": true}\n',
        "pkg/store/store.go": GO_STORE,
        "src/ledger.rs": RUST_LEDGER,
        "include/ring.hpp": CPP_RING,
        "worker/dispatch.py": PY_DISPATCH,
        "api/queue.js": JS_QUEUE,
    }
    for i in range(1, 7):
        files[f"modules/mod_{i}.js"] = _big_module(i)

    for rel, content in files.items():
        p = ws / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=ws, check=True)
    subprocess.run(["git", "add", "."], cwd=ws, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial fixture"], cwd=ws, check=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
