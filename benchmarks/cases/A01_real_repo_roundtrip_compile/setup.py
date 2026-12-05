#!/usr/bin/env python3
"""Materializes a 5-language real compilable & testable monorepo for Tier A integrity proofs."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def _write(root: Path, rel: str, content: str) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(content, encoding="utf-8")


def setup(ws: Path) -> None:
    ws.mkdir(parents=True, exist_ok=True)

    # 1. Rust Cargo package (no external crates -> 100% offline buildable)
    _write(ws, "rust_ledger/Cargo.toml", """[package]
name = "rust_ledger"
version = "0.1.0"
edition = "2021"
""")
    _write(ws, "rust_ledger/src/model.rs", """#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Credit,
    Debit,
    Fee { bps: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub amount_cents: i64,
    pub kind: EntryKind,
}

impl Entry {
    pub fn signed_delta(&self) -> i64 {
        match self.kind {
            EntryKind::Credit => self.amount_cents,
            EntryKind::Debit => -self.amount_cents,
            EntryKind::Fee { bps } => -((self.amount_cents * i64::from(bps)) / 10_000),
        }
    }
}
""")
    _write(ws, "rust_ledger/src/lib.rs", """pub mod model;

use model::{Entry, EntryKind};

pub struct Ledger {
    entries: Vec<Entry>,
}

impl Ledger {
    pub fn new() -> Self {
        Self { entries: Vec::new() }
    }

    pub fn push(&mut self, entry: Entry) {
        self.entries.push(entry);
    }

    pub fn net_balance(&self) -> i64 {
        let mut total = 0i64;
        for e in &self.entries {
            total = total.saturating_add(e.signed_delta());
        }
        total
    }

    pub fn count_by_kind(&self) -> (usize, usize, usize) {
        let (mut c, mut d, mut f) = (0, 0, 0);
        for e in &self.entries {
            match e.kind {
                EntryKind::Credit => c += 1,
                EntryKind::Debit => d += 1,
                EntryKind::Fee { .. } => f += 1,
            }
        }
        (c, d, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_computes_net_balance_and_counts() {
        let mut l = Ledger::new();
        l.push(Entry { id: "e1".into(), amount_cents: 10_000, kind: EntryKind::Credit });
        l.push(Entry { id: "e2".into(), amount_cents: 2_500, kind: EntryKind::Debit });
        l.push(Entry { id: "e3".into(), amount_cents: 10_000, kind: EntryKind::Fee { bps: 250 } });
        assert_eq!(l.net_balance(), 7_250);
        assert_eq!(l.count_by_kind(), (1, 1, 1));
    }
}
""")

    # 2. Go module with interfaces, channels, and unit tests
    _write(ws, "go_router/go.mod", "module example.com/gorouter\n\ngo 1.22\n")
    _write(ws, "go_router/router.go", """package gorouter

import "strings"

type Route struct {
	Method  string
	Prefix  string
	Handler string
}

type Router struct {
	routes []Route
}

func NewRouter() *Router {
	return &Router{routes: make([]Route, 0)}
}

func (r *Router) Add(method, prefix, handler string) {
	r.routes = append(r.routes, Route{
		Method:  strings.ToUpper(method),
		Prefix:  prefix,
		Handler: handler,
	})
}

func (r *Router) Resolve(method, path string) (string, bool) {
	m := strings.ToUpper(method)
	bestLen := -1
	bestHandler := ""
	for _, rt := range r.routes {
		if rt.Method == m && strings.HasPrefix(path, rt.Prefix) && len(rt.Prefix) > bestLen {
			bestLen = len(rt.Prefix)
			bestHandler = rt.Handler
		}
	}
	if bestLen < 0 {
		return "", false
	}
	return bestHandler, true
}
""")
    _write(ws, "go_router/router_test.go", """package gorouter

import "testing"

func TestLongestPrefixResolve(t *testing.T) {
	r := NewRouter()
	r.Add("get", "/api", "apiRoot")
	r.Add("GET", "/api/v2/users", "usersV2")
	r.Add("POST", "/api/v2/users", "createUser")

	got, ok := r.Resolve("get", "/api/v2/users/42")
	if !ok || got != "usersV2" {
		t.Fatalf("expected usersV2, got %q (ok=%v)", got, ok)
	}
	if _, ok := r.Resolve("DELETE", "/api/v2/users/42"); ok {
		t.Fatalf("expected no match for DELETE")
	}
}
""")

    # 3. Python multi-module package with dataclasses & unittest
    _write(ws, "py_scheduler/scheduler/__init__.py", "")
    _write(ws, "py_scheduler/scheduler/models.py", """from dataclasses import dataclass


@dataclass(frozen=True)
class Job:
    name: str
    priority: int
    duration_ms: int
    retries: int = 0
""")
    _write(ws, "py_scheduler/scheduler/engine.py", """from scheduler.models import Job


class JobQueue:
    def __init__(self, max_budget_ms: int) -> None:
        self.max_budget_ms = max_budget_ms
        self._jobs: list[Job] = []

    def submit(self, job: Job) -> None:
        if job.duration_ms <= 0:
            raise ValueError("duration_ms must be positive")
        self._jobs.append(job)

    def select_batch(self) -> list[Job]:
        ordered = sorted(self._jobs, key=lambda j: (-j.priority, j.duration_ms, j.name))
        picked: list[Job] = []
        used = 0
        for job in ordered:
            if used + job.duration_ms <= self.max_budget_ms:
                picked.append(job)
                used += job.duration_ms
        return picked
""")
    _write(ws, "py_scheduler/tests/test_engine.py", """import unittest
from scheduler.engine import JobQueue
from scheduler.models import Job


class TestJobQueue(unittest.TestCase):
    def test_priority_budget_selection(self) -> None:
        q = JobQueue(max_budget_ms=100)
        q.submit(Job("low", priority=1, duration_ms=40))
        q.submit(Job("high_big", priority=10, duration_ms=70))
        q.submit(Job("high_small", priority=10, duration_ms=30))
        q.submit(Job("mid", priority=5, duration_ms=50))
        names = [j.name for j in q.select_batch()]
        self.assertEqual(names, ["high_small", "high_big"])
""")

    # 4. Node.js ESM project with node:test
    _write(ws, "js_store/package.json", '{"name":"js_store","version":"1.0.0","type":"module"}\n')
    _write(ws, "js_store/src/cache.js", """export class TtlCache {
  constructor(defaultTtlMs = 1000) {
    this.defaultTtlMs = defaultTtlMs;
    this.entries = new Map();
  }

  set(key, value, nowMs, ttlMs = this.defaultTtlMs) {
    this.entries.set(key, { value, expiresAt: nowMs + ttlMs });
  }

  get(key, nowMs) {
    const item = this.entries.get(key);
    if (!item) {
      return undefined;
    }
    if (nowMs >= item.expiresAt) {
      this.entries.delete(key);
      return undefined;
    }
    return item.value;
  }

  prune(nowMs) {
    let removed = 0;
    for (const [k, v] of this.entries.entries()) {
      if (nowMs >= v.expiresAt) {
        this.entries.delete(k);
        removed += 1;
      }
    }
    return removed;
  }
}
""")
    _write(ws, "js_store/test/cache.test.js", """import test from "node:test";
import assert from "node:assert/strict";
import { TtlCache } from "../src/cache.js";

test("TtlCache expires and prunes stale entries", () => {
  const c = new TtlCache(500);
  c.set("a", 1, 1000);
  c.set("b", 2, 1000, 1500);
  assert.equal(c.get("a", 1499), 1);
  assert.equal(c.get("a", 1500), undefined);
  assert.equal(c.prune(2600), 1);
  assert.equal(c.get("b", 2600), undefined);
});
""")

    # 5. C++17 project with header, implementation, and unit test binary
    _write(ws, "cpp_metrics/stats.hpp", """#pragma once
#include <vector>

struct Summary {
    int count;
    long long sum;
    int min_val;
    int max_val;
};

Summary summarize(const std::vector<int>& values);
""")
    _write(ws, "cpp_metrics/stats.cpp", """#include "stats.hpp"

Summary summarize(const std::vector<int>& values) {
    if (values.empty()) {
        return Summary{0, 0, 0, 0};
    }
    long long total = 0;
    int lo = values[0];
    int hi = values[0];
    for (int v : values) {
        total += v;
        if (v < lo) lo = v;
        if (v > hi) hi = v;
    }
    return Summary{static_cast<int>(values.size()), total, lo, hi};
}
""")
    _write(ws, "cpp_metrics/test_stats.cpp", """#include "stats.hpp"
#include <cassert>
#include <vector>

int main() {
    auto s = summarize(std::vector<int>{4, -2, 10, 8});
    assert(s.count == 4);
    assert(s.sum == 20);
    assert(s.min_val == -2);
    assert(s.max_val == 10);
    auto e = summarize(std::vector<int>{});
    assert(e.count == 0 && e.sum == 0);
    return 0;
}
""")

    _write(ws, "aice.config.json", '{"enabled": true}\n')
    subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=ws, check=True)
    subprocess.run(["git", "add", "."], cwd=ws, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial monorepo"], cwd=ws, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
