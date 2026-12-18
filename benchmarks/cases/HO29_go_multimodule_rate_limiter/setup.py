#!/usr/bin/env python3
"""Setup script for HO29_go_multimodule_rate_limiter: multi-package Go quota broker."""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

BASE_FILES: dict[str, str] = {
    ".gitignore": """bin/
*.test
coverage.out
""",
    "go.mod": """module quotabroker

go 1.22
""",
    "README.md": """# quotabroker — Multi-Package Go Rate Limiter & Quota Broker

Per-tenant/endpoint policy registry, fractional token bucket, concurrent sliding-window counter, admission broker, CSV audit exporter, and CLI.

## Packages
- `internal/policy` — Tenant/endpoint quota rules and resolution.
- `internal/bucket` — Fractional token-bucket limiter with retry-after calculation.
- `internal/window` — Sliding-window timestamp counter.
- `internal/broker` — Combined admission broker and telemetry counters.
- `internal/audit` — Deterministic CSV summary exporter.
- `cmd/quotactl` — Offline CLI smoke runner.
""",
    "internal/policy/policy.go": """package policy

import (
	"errors"
	"fmt"
	"strings"
)

// Rule defines combined token-bucket and sliding-window limits for a tenant/endpoint pair.
type Rule struct {
	Tenant       string
	Endpoint     string
	Tier         string
	Burst        int
	RefillPerSec float64
	WindowMs     int64
	WindowMax    int
}

// Validate verifies that all numeric quota limits are strictly positive.
func (r Rule) Validate() error {
	if strings.TrimSpace(r.Tenant) == "" {
		return errors.New("policy: tenant must not be empty")
	}
	if strings.TrimSpace(r.Endpoint) == "" {
		return errors.New("policy: endpoint must not be empty")
	}
	// BUG: skips Burst and RefillPerSec validation for "standard" tier
	if r.Tier != "standard" {
		if r.Burst <= 0 {
			return fmt.Errorf("policy: burst must be > 0, got %d", r.Burst)
		}
		if r.RefillPerSec <= 0 {
			return fmt.Errorf("policy: refill_per_sec must be > 0, got %v", r.RefillPerSec)
		}
	}
	if r.WindowMs <= 0 {
		return fmt.Errorf("policy: window_ms must be > 0, got %d", r.WindowMs)
	}
	if r.WindowMax <= 0 {
		return fmt.Errorf("policy: window_max must be > 0, got %d", r.WindowMax)
	}
	return nil
}

// Registry stores per-tenant and per-endpoint quota rules.
type Registry struct {
	rules        map[string]Rule
	defaultRule  Rule
}

// NewRegistry creates a registry with a validated fallback default rule.
func NewRegistry(fallback Rule) (*Registry, error) {
	if err := fallback.Validate(); err != nil {
		return nil, err
	}
	return &Registry{
		rules:       make(map[string]Rule),
		defaultRule: fallback,
	}, nil
}

func ruleKey(tenant, endpoint string) string {
	return tenant + "::" + endpoint
}

// Register validates and stores a rule for (rule.Tenant, rule.Endpoint).
func (reg *Registry) Register(rule Rule) error {
	if err := rule.Validate(); err != nil {
		return err
	}
	reg.rules[ruleKey(rule.Tenant, rule.Endpoint)] = rule
	return nil
}

// Resolve looks up the most specific rule for (tenant, endpoint):
// 1. exact (tenant, endpoint)
// 2. tenant wildcard (tenant, "*")
// 3. registry fallback defaultRule
func (reg *Registry) Resolve(tenant, endpoint string) Rule {
	// BUG: checks tenant wildcard "*" BEFORE exact (tenant, endpoint), ignoring overrides
	if wildcard, ok := reg.rules[ruleKey(tenant, "*")]; ok {
		return wildcard
	}
	if exact, ok := reg.rules[ruleKey(tenant, endpoint)]; ok {
		return exact
	}
	return reg.defaultRule
}
""",
    "internal/bucket/bucket.go": """package bucket

import (
	"math"
	"sync"
)

// Bucket implements a fractional token bucket with millisecond timestamps.
type Bucket struct {
	mu           sync.Mutex
	burst        float64
	refillPerSec float64
	tokens       float64
	lastRefillMs int64
	initialized  bool
}

// New creates a full token bucket with the given burst capacity and refill rate.
func New(burst int, refillPerSec float64) *Bucket {
	return &Bucket{
		burst:        float64(burst),
		refillPerSec: refillPerSec,
		tokens:       float64(burst),
	}
}

// Tokens returns the current token balance after refilling up to nowMs.
func (b *Bucket) Tokens(nowMs int64) float64 {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.refillLocked(nowMs)
	return b.tokens
}

func (b *Bucket) refillLocked(nowMs int64) {
	if !b.initialized {
		b.lastRefillMs = nowMs
		b.initialized = true
		return
	}
	if nowMs <= b.lastRefillMs {
		return
	}
	elapsedMs := nowMs - b.lastRefillMs
	// BUG: integer-divides elapsedMs by 1000 (drops sub-second refills) and caps at burst - 1
	wholeSecs := float64(elapsedMs / 1000)
	added := wholeSecs * b.refillPerSec
	if added > 0 {
		b.tokens += added
		if b.tokens > b.burst-1 {
			b.tokens = b.burst - 1
		}
		b.lastRefillMs = nowMs
	}
}

// AllowN attempts to consume `cost` tokens at `nowMs`.
// Returns (true, 0) if allowed; otherwise leaves token balance unchanged and returns (false, retryAfterMs).
func (b *Bucket) AllowN(nowMs int64, cost int) (bool, int64) {
	b.mu.Lock()
	defer b.mu.Unlock()

	if cost <= 0 {
		return false, 0
	}
	b.refillLocked(nowMs)

	need := float64(cost)
	if b.tokens >= need {
		b.tokens -= need
		return true, 0
	}

	// BUG: drains remaining tokens to 0 on denial and computes floor instead of ceil retryAfterMs
	deficit := need - b.tokens
	b.tokens = 0
	retryMs := int64(math.Floor(deficit * 1000.0 / b.refillPerSec))
	if retryMs < 1 {
		retryMs = 1
	}
	return false, retryMs
}
""",
    "internal/window/sliding.go": """package window

// SlidingWindow tracks event timestamps per key over a sliding millisecond window.
type SlidingWindow struct {
	// BUG: missing sync.Mutex causes data races under concurrent Record/Count/Prune
	events map[string][]int64
}

// NewSlidingWindow initializes an empty sliding-window store.
func NewSlidingWindow() *SlidingWindow {
	return &SlidingWindow{
		events: make(map[string][]int64),
	}
}

func (w *SlidingWindow) pruneLocked(key string, nowMs, windowMs int64) []int64 {
	list := w.events[key]
	if len(list) == 0 {
		return nil
	}
	kept := list[:0]
	for _, ts := range list {
		// BUG: uses strict `<` instead of `<=`, prematurely dropping events at exact boundary nowMs - ts == windowMs
		if nowMs-ts < windowMs {
			kept = append(kept, ts)
		}
	}
	if len(kept) == 0 {
		delete(w.events, key)
		return nil
	}
	w.events[key] = kept
	return kept
}

// Prune removes expired timestamps for key and returns the active count.
func (w *SlidingWindow) Prune(key string, nowMs, windowMs int64) int {
	return len(w.pruneLocked(key, nowMs, windowMs))
}

// Count returns the number of active events within [nowMs - windowMs, nowMs] and the oldest timestamp (0 if none).
func (w *SlidingWindow) Count(key string, nowMs, windowMs int64) (int, int64) {
	kept := w.pruneLocked(key, nowMs, windowMs)
	if len(kept) == 0 {
		return 0, 0
	}
	oldest := kept[0]
	for _, ts := range kept[1:] {
		if ts < oldest {
			oldest = ts
		}
	}
	return len(kept), oldest
}

// Record appends nowMs after pruning expired timestamps and returns the new active count.
func (w *SlidingWindow) Record(key string, nowMs, windowMs int64) int {
	kept := w.pruneLocked(key, nowMs, windowMs)
	kept = append(kept, nowMs)
	w.events[key] = kept
	return len(kept)
}
""",
    "internal/broker/broker.go": """package broker

import (
	"sync"

	"quotabroker/internal/audit"
	"quotabroker/internal/bucket"
	"quotabroker/internal/policy"
	"quotabroker/internal/window"
)

// Request represents an incoming API request to be evaluated against quota rules.
type Request struct {
	Tenant   string
	Endpoint string
	Cost     int
	NowMs    int64
}

// Decision describes the admission outcome for a Request.
type Decision struct {
	Allowed      bool
	Reason       string
	RetryAfterMs int64
	WindowCount  int
	RuleTier     string
}

// Broker enforces per-(tenant, endpoint) token-bucket and sliding-window quotas.
type Broker struct {
	mu       sync.Mutex
	registry *policy.Registry
	buckets  map[string]*bucket.Bucket
	windows  *window.SlidingWindow
	stats    map[string]*audit.TenantStats
}

// New creates a Broker backed by the given policy registry.
func New(reg *policy.Registry) *Broker {
	return &Broker{
		registry: reg,
		buckets:  make(map[string]*bucket.Bucket),
		windows:  window.NewSlidingWindow(),
		stats:    make(map[string]*audit.TenantStats),
	}
}

func (b *Broker) scopeKey(tenant, endpoint string) string {
	return tenant + "::" + endpoint
}

func (b *Broker) getOrCreateBucketLocked(key string, rule policy.Rule) *bucket.Bucket {
	bkt, ok := b.buckets[key]
	if !ok {
		bkt = bucket.New(rule.Burst, rule.RefillPerSec)
		b.buckets[key] = bkt
	}
	return bkt
}

func (b *Broker) recordStatLocked(tenant string, allowed bool) {
	st, ok := b.stats[tenant]
	if !ok {
		st = &audit.TenantStats{TenantID: tenant}
		b.stats[tenant] = st
	}
	if allowed {
		st.AllowedCount++
	} else {
		st.DeniedCount++
	}
}

// Evaluate checks whether req is admitted under both sliding-window and token-bucket limits.
func (b *Broker) Evaluate(req Request) Decision {
	rule := b.registry.Resolve(req.Tenant, req.Endpoint)
	key := b.scopeKey(req.Tenant, req.Endpoint)

	b.mu.Lock()
	bkt := b.getOrCreateBucketLocked(key, rule)
	b.mu.Unlock()

	cost := req.Cost
	if cost == 0 {
		cost = 1
	}

	// BUG: records into sliding window BEFORE checking token bucket,
	// so token-bucket-denied requests still pollute the sliding window!
	curCount, oldestTs := b.windows.Count(key, req.NowMs, rule.WindowMs)
	if curCount+1 > rule.WindowMax {
		retryMs := oldestTs + rule.WindowMs - req.NowMs + 1
		if retryMs < 1 {
			retryMs = 1
		}
		b.mu.Lock()
		b.recordStatLocked(req.Tenant, false)
		b.mu.Unlock()
		return Decision{
			Allowed:      false,
			Reason:       "window_limit_exceeded",
			RetryAfterMs: retryMs,
			WindowCount:  curCount,
			RuleTier:     rule.Tier,
		}
	}

	newCount := b.windows.Record(key, req.NowMs, rule.WindowMs)
	ok, retryMs := bkt.AllowN(req.NowMs, cost)
	if !ok {
		b.mu.Lock()
		b.recordStatLocked(req.Tenant, false)
		b.mu.Unlock()
		return Decision{
			Allowed:      false,
			Reason:       "token_bucket_exhausted",
			RetryAfterMs: retryMs,
			WindowCount:  newCount,
			RuleTier:     rule.Tier,
		}
	}

	b.mu.Lock()
	b.recordStatLocked(req.Tenant, true)
	b.mu.Unlock()
	return Decision{
		Allowed:      true,
		Reason:       "allowed",
		RetryAfterMs: 0,
		WindowCount:  newCount,
		RuleTier:     rule.Tier,
	}
}

// SnapshotStats returns a copy of accumulated per-tenant admission statistics.
func (b *Broker) SnapshotStats() map[string]audit.TenantStats {
	b.mu.Lock()
	defer b.mu.Unlock()
	out := make(map[string]audit.TenantStats, len(b.stats))
	for k, v := range b.stats {
		out[k] = *v
	}
	return out
}
""",
    "internal/audit/export.go": """package audit

import (
	"fmt"
	"strings"
)

// TenantStats aggregates admission counts for a single tenant.
type TenantStats struct {
	TenantID     string
	AllowedCount int64
	DeniedCount  int64
}

// DenyRateBps computes integer basis points of denied requests (rounded half-up).
func (s TenantStats) DenyRateBps() int64 {
	total := s.AllowedCount + s.DeniedCount
	if total <= 0 {
		return 0
	}
	return (s.DeniedCount*10000 + total/2) / total
}

// FormatSummaryCSV renders tenant stats as a deterministic CSV table sorted by tenant_id.
func FormatSummaryCSV(stats map[string]TenantStats) string {
	var sb strings.Builder
	sb.WriteString("tenant_id,allowed_count,denied_count,deny_rate_bps\\n")
	// BUG: iterates map in random order and swaps AllowedCount / DeniedCount columns
	for _, st := range stats {
		sb.WriteString(fmt.Sprintf(
			"%s,%d,%d,%d\\n",
			st.TenantID,
			st.DeniedCount,
			st.AllowedCount,
			st.DenyRateBps(),
		))
	}
	return sb.String()
}
""",
    "cmd/quotactl/main.go": """package main

import (
	"fmt"
	"os"

	"quotabroker/internal/audit"
	"quotabroker/internal/broker"
	"quotabroker/internal/policy"
)

func main() {
	reg, err := policy.NewRegistry(policy.Rule{
		Tenant:       "default",
		Endpoint:     "*",
		Tier:         "standard",
		Burst:        10,
		RefillPerSec: 5.0,
		WindowMs:     1000,
		WindowMax:    20,
	})
	if err != nil {
		fmt.Fprintf(os.Stderr, "init error: %v\\n", err)
		os.Exit(1)
	}
	brk := broker.New(reg)
	_ = brk.Evaluate(broker.Request{Tenant: "acme", Endpoint: "/v1/jobs", Cost: 1, NowMs: 1000})
	fmt.Print(audit.FormatSummaryCSV(brk.SnapshotStats()))
}
""",
    "internal/policy/policy_test.go": """package policy

import "testing"

func Test01ValidateRejectsZeroBurstOnStandardTier(t *testing.T) {
	bad := Rule{
		Tenant:       "t1",
		Endpoint:     "*",
		Tier:         "standard",
		Burst:        0,
		RefillPerSec: 10,
		WindowMs:     1000,
		WindowMax:    50,
	}
	if err := bad.Validate(); err == nil {
		t.Fatalf("expected error for standard tier with Burst=0, got nil")
	}
}

func Test02ValidateRejectsNonPositiveRefillOnStandardTier(t *testing.T) {
	bad := Rule{
		Tenant:       "t1",
		Endpoint:     "*",
		Tier:         "standard",
		Burst:        5,
		RefillPerSec: 0,
		WindowMs:     1000,
		WindowMax:    50,
	}
	if err := bad.Validate(); err == nil {
		t.Fatalf("expected error for standard tier with RefillPerSec=0, got nil")
	}
}

func Test03ResolvePrefersExactEndpointOverrideOverWildcard(t *testing.T) {
	reg, err := NewRegistry(Rule{
		Tenant: "default", Endpoint: "*", Tier: "free",
		Burst: 2, RefillPerSec: 1, WindowMs: 1000, WindowMax: 5,
	})
	if err != nil {
		t.Fatalf("NewRegistry failed: %v", err)
	}
	_ = reg.Register(Rule{
		Tenant: "acme", Endpoint: "*", Tier: "standard",
		Burst: 10, RefillPerSec: 5, WindowMs: 1000, WindowMax: 20,
	})
	_ = reg.Register(Rule{
		Tenant: "acme", Endpoint: "/v1/export", Tier: "enterprise",
		Burst: 3, RefillPerSec: 1, WindowMs: 1000, WindowMax: 4,
	})

	got := reg.Resolve("acme", "/v1/export")
	if got.Tier != "enterprise" || got.Burst != 3 {
		t.Fatalf("expected exact override (enterprise, burst=3), got %+v", got)
	}
	wild := reg.Resolve("acme", "/v1/other")
	if wild.Tier != "standard" || wild.Burst != 10 {
		t.Fatalf("expected wildcard rule (standard, burst=10), got %+v", wild)
	}
}
""",
    "internal/bucket/bucket_test.go": """package bucket

import "testing"

func Test04SubSecondRefillAndFullBurstCap(t *testing.T) {
	b := New(5, 10.0) // 10 tokens/sec => 1 token per 100ms
	if ok, _ := b.AllowN(1000, 5); !ok {
		t.Fatalf("initial burst consume must succeed")
	}
	// After 250ms, should have 2.5 tokens -> cost 2 succeeds, leaving 0.5
	if ok, _ := b.AllowN(1250, 2); !ok {
		t.Fatalf("expected 2.5 tokens after 250ms to allow cost=2")
	}
	// After long idle, tokens must cap at exact Burst (5), not Burst-1 (4)
	if tok := b.Tokens(5000); tok != 5.0 {
		t.Fatalf("expected full burst 5.0, got %v", tok)
	}
}

func Test05DeniedRequestDoesNotDrainTokensAndComputesCeilRetry(t *testing.T) {
	b := New(5, 4.0) // 4 tokens/sec => 250ms per token
	if ok, _ := b.AllowN(1000, 3); !ok {
		t.Fatalf("consume 3 failed")
	}
	// 2 tokens left; requesting 5 needs 3 more tokens => 750ms
	ok, retryMs := b.AllowN(1000, 5)
	if ok {
		t.Fatalf("expected denial when requesting 5 with 2 remaining")
	}
	if retryMs != 750 {
		t.Fatalf("expected retryAfterMs=750, got %d", retryMs)
	}
	// Tokens must remain untouched at 2, so cost=2 succeeds immediately
	if ok2, _ := b.AllowN(1000, 2); !ok2 {
		t.Fatalf("denied request must not drain remaining tokens")
	}
}

func Test06InvalidZeroOrNegativeCostRejected(t *testing.T) {
	b := New(5, 5.0)
	if ok, retry := b.AllowN(1000, 0); ok || retry != 0 {
		t.Fatalf("expected (false, 0) for cost=0, got (%v, %d)", ok, retry)
	}
	if ok, retry := b.AllowN(1000, -2); ok || retry != 0 {
		t.Fatalf("expected (false, 0) for cost=-2, got (%v, %d)", ok, retry)
	}
}
""",
    "internal/window/sliding_test.go": """package window

import (
	"sync"
	"testing"
)

func Test07SlidingWindowInclusiveBoundary(t *testing.T) {
	w := NewSlidingWindow()
	w.Record("k", 1000, 500)
	w.Record("k", 1200, 500)
	// At nowMs=1500, 1500-1000 == 500 (inclusive) -> both remain active
	cnt, oldest := w.Count("k", 1500, 500)
	if cnt != 2 || oldest != 1000 {
		t.Fatalf("expected count=2 oldest=1000 at boundary, got count=%d oldest=%d", cnt, oldest)
	}
	// At nowMs=1501, 1501-1000 == 501 > 500 -> 1000 pruned
	cnt2, oldest2 := w.Count("k", 1501, 500)
	if cnt2 != 1 || oldest2 != 1200 {
		t.Fatalf("expected count=1 oldest=1200 after boundary, got count=%d oldest=%d", cnt2, oldest2)
	}
}

func Test08SlidingWindowConcurrentRaceSafe(t *testing.T) {
	w := NewSlidingWindow()
	var wg sync.WaitGroup
	for g := 0; g < 8; g++ {
		wg.Add(1)
		go func(id int) {
			defer wg.Done()
			for i := 0; i < 40; i++ {
				now := int64(1000 + i*10 + id)
				w.Record("shared", now, 200)
				w.Count("shared", now, 200)
			}
		}(g)
	}
	wg.Wait()
}
""",
    "internal/broker/broker_test.go": """package broker

import (
	"strings"
	"testing"

	"quotabroker/internal/audit"
	"quotabroker/internal/policy"
)

func newTestBroker(t *testing.T) *Broker {
	t.Helper()
	reg, err := policy.NewRegistry(policy.Rule{
		Tenant:       "default",
		Endpoint:     "*",
		Tier:         "standard",
		Burst:        4,
		RefillPerSec: 2.0,
		WindowMs:     1000,
		WindowMax:    3,
	})
	if err != nil {
		t.Fatalf("NewRegistry: %v", err)
	}
	return New(reg)
}

func Test09TokenBucketDenialDoesNotPolluteSlidingWindow(t *testing.T) {
	brk := newTestBroker(t)
	// First request costs 4 (drains burst, window count = 1)
	d1 := brk.Evaluate(Request{Tenant: "t1", Endpoint: "/api", Cost: 4, NowMs: 1000})
	if !d1.Allowed || d1.WindowCount != 1 {
		t.Fatalf("expected d1 allowed with window=1, got %+v", d1)
	}
	// Second request denied by token bucket -> must NOT increment window count
	d2 := brk.Evaluate(Request{Tenant: "t1", Endpoint: "/api", Cost: 1, NowMs: 1000})
	if d2.Allowed || d2.Reason != "token_bucket_exhausted" {
		t.Fatalf("expected token_bucket_exhausted, got %+v", d2)
	}
	if d2.WindowCount != 1 {
		t.Fatalf("denied bucket request polluted sliding window: got count=%d, want 1", d2.WindowCount)
	}
	// After 500ms (1 token refilled), request succeeds and window count becomes 2
	d3 := brk.Evaluate(Request{Tenant: "t1", Endpoint: "/api", Cost: 1, NowMs: 1500})
	if !d3.Allowed || d3.WindowCount != 2 {
		t.Fatalf("expected d3 allowed with window=2, got %+v", d3)
	}
}

func Test10SlidingWindowLimitDeniesWithRetryAfter(t *testing.T) {
	brk := newTestBroker(t)
	for i := 0; i < 3; i++ {
		d := brk.Evaluate(Request{Tenant: "t2", Endpoint: "/api", Cost: 1, NowMs: int64(2000 + i*10)})
		if !d.Allowed {
			t.Fatalf("req %d should be allowed: %+v", i, d)
		}
	}
	// 4th request within 1000ms hits WindowMax=3; oldest=2000 -> retry = 2000 + 1000 - 2030 + 1 = 971
	d4 := brk.Evaluate(Request{Tenant: "t2", Endpoint: "/api", Cost: 1, NowMs: 2030})
	if d4.Allowed || d4.Reason != "window_limit_exceeded" || d4.RetryAfterMs != 971 {
		t.Fatalf("unexpected window denial: %+v", d4)
	}
}

func Test11AuditCSVSortsDeterministicallyAndPlacesColumnsCorrectly(t *testing.T) {
	stats := map[string]audit.TenantStats{
		"zeta":  {TenantID: "zeta", AllowedCount: 9, DeniedCount: 1},
		"alpha": {TenantID: "alpha", AllowedCount: 3, DeniedCount: 1},
	}
	csv := audit.FormatSummaryCSV(stats)
	lines := strings.Split(strings.TrimSpace(csv), "\\n")
	if len(lines) != 3 {
		t.Fatalf("expected 3 CSV lines, got %d: %q", len(lines), csv)
	}
	if lines[0] != "tenant_id,allowed_count,denied_count,deny_rate_bps" {
		t.Fatalf("bad header: %q", lines[0])
	}
	if lines[1] != "alpha,3,1,2500" {
		t.Fatalf("expected alpha row first with allowed=3,denied=1, got %q", lines[1])
	}
	if lines[2] != "zeta,9,1,1000" {
		t.Fatalf("expected zeta row second with allowed=9,denied=1, got %q", lines[2])
	}
}

func Test12BrokerSnapshotTracksAllowedAndDeniedCounts(t *testing.T) {
	brk := newTestBroker(t)
	brk.Evaluate(Request{Tenant: "acme", Endpoint: "/a", Cost: 4, NowMs: 100})
	brk.Evaluate(Request{Tenant: "acme", Endpoint: "/a", Cost: 1, NowMs: 100})
	snap := brk.SnapshotStats()
	if snap["acme"].AllowedCount != 1 || snap["acme"].DeniedCount != 1 {
		t.Fatalf("unexpected stats: %+v", snap["acme"])
	}
}
""",
}


def _write_files(workspace: Path, mapping: dict[str, str]) -> None:
    for rel, content in mapping.items():
        target = workspace / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content.lstrip("\n"), encoding="utf-8")


def _git_commit(workspace: Path, message: str, author: str, email: str, iso_date: str) -> None:
    env = dict(os.environ)
    env["GIT_AUTHOR_NAME"] = author
    env["GIT_AUTHOR_EMAIL"] = email
    env["GIT_COMMITTER_NAME"] = author
    env["GIT_COMMITTER_EMAIL"] = email
    env["GIT_AUTHOR_DATE"] = iso_date
    env["GIT_COMMITTER_DATE"] = iso_date
    subprocess.run(["git", "add", "."], cwd=workspace, check=True, env=env)
    subprocess.run(["git", "commit", "-q", "-m", message], cwd=workspace, check=True, env=env)


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)

    # Commit 1: module scaffold, policy, and bucket
    c1 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in (".gitignore", "go.mod", "README.md", "internal/policy/policy.go", "internal/bucket/bucket.go")
    }
    _write_files(workspace, c1)
    _git_commit(
        workspace,
        "feat(quota): scaffold policy registry and token bucket",
        "Devon Park",
        "devon@quotabroker.local",
        "2026-09-03T08:30:00Z",
    )

    # Commit 2: sliding window and audit exporter
    c2 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in ("internal/window/sliding.go", "internal/audit/export.go")
    }
    _write_files(workspace, c2)
    _git_commit(
        workspace,
        "feat(quota): add sliding-window counter and CSV audit exporter",
        "Sofia Lind",
        "sofia@quotabroker.local",
        "2026-09-06T13:15:00Z",
    )

    # Commit 3: broker and CLI entrypoint
    c3 = {
        k: v
        for k, v in BASE_FILES.items()
        if k in ("internal/broker/broker.go", "cmd/quotactl/main.go")
    }
    _write_files(workspace, c3)
    _git_commit(
        workspace,
        "feat(broker): integrate policy, bucket, and window into Broker + quotactl",
        "Devon Park",
        "devon@quotabroker.local",
        "2026-09-09T11:40:00Z",
    )

    # Commit 4: baseline tests exposing defects
    c4 = {k: v for k, v in BASE_FILES.items() if k.endswith("_test.go")}
    _write_files(workspace, c4)
    _git_commit(
        workspace,
        "test(quota): add race, boundary, non-pollution, and CSV audit regression tests",
        "Sofia Lind",
        "sofia@quotabroker.local",
        "2026-09-13T16:00:00Z",
    )


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
