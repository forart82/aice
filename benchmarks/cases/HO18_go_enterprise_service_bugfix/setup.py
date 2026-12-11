#!/usr/bin/env python3
"""Materialize the ChronoFlow enterprise Go repository inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASELINE_VISIBLE_TESTS = 37

FILES: dict[str, str] = {
    'README.md': r"""# ChronoFlow Engine

Enterprise multi-tenant distributed job orchestrator and workflow execution engine written in pure Go (stdlib only).

## Package Layout

- `internal/model`: Core domain models, job lifecycle state machine, tenant quota profiles, canonical binary codec, and structured error taxonomy.
- `internal/ratelimit`: Token bucket, sliding window, leaky bucket, and hierarchical multi-tenant `QuotaManager` with weighted burst borrowing and in-flight concurrency control.
- `internal/wal`: CRC32-verified write-ahead log, segmented storage, crash-tail recovery, and snapshot compaction.
- `internal/dag`: Workflow DAG representation, cycle validator, topological & critical-path planner, and conditional edge predicate engine.
- `internal/scheduler`: Fair-share priority queue, retry backoff & retry-storm budget, worker registry, fenced lease manager, and top-level `Orchestrator`.
- `internal/health`: Sliding-window circuit breaker and flap-damped subsystem health monitor.
- `internal/metrics`: Thread-safe bucketed latency histograms, cardinality-guarded registry, and Prometheus exposition.
- `internal/gateway`: HTTP/JSON API gateway, middleware stack, and TTL-bounded idempotency store.

## Verification

```bash
go vet ./... && go test -race ./...
```
""",
    'go.mod': r"""module github.com/chronoflow/engine

go 1.22
""",
    'internal/dag/dag_test.go': r"""package dag

import (
	"errors"
	"testing"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

func buildSampleDiamondDAG(t *testing.T) *WorkflowDAG {
	t.Helper()
	g := NewWorkflowDAG("wf-diamond", "tenant-1")
	nodes := []NodeSpec{
		{Key: "extract", Priority: model.PriorityHigh, EstimatedRun: 5 * time.Second, CostUnits: 2},
		{Key: "transform_a", Priority: model.PriorityNormal, EstimatedRun: 12 * time.Second, CostUnits: 4},
		{Key: "transform_b", Priority: model.PriorityHigh, EstimatedRun: 4 * time.Second, CostUnits: 2},
		{Key: "load", Priority: model.PriorityCritical, EstimatedRun: 3 * time.Second, CostUnits: 3},
	}
	for _, n := range nodes {
		if err := g.AddNode(n); err != nil {
			t.Fatalf("AddNode(%s): %v", n.Key, err)
		}
	}
	edges := []Edge{
		{From: "extract", To: "transform_a", Mode: DepOnSuccess},
		{From: "extract", To: "transform_b", Mode: DepOnSuccess},
		{From: "transform_a", To: "load", Mode: DepOnSuccess},
		{From: "transform_b", To: "load", Mode: DepOnSuccess},
	}
	for _, e := range edges {
		if err := g.AddEdge(e); err != nil {
			t.Fatalf("AddEdge(%s->%s): %v", e.From, e.To, err)
		}
	}
	return g
}

func TestWorkflowDAGValidationAndCycleDetection(t *testing.T) {
	t.Parallel()
	g := buildSampleDiamondDAG(t)
	report, err := Validate(g, DefaultValidationLimits())
	if err != nil || !report.Valid {
		t.Fatalf("expected valid diamond DAG, got report=%+v err=%v", report, err)
	}

	// Introduce a cycle: load -> extract.
	if err := g.AddEdge(Edge{From: "load", To: "extract", Mode: DepOnSuccess}); err != nil {
		t.Fatalf("AddEdge cycle failed: %v", err)
	}
	_, err = Validate(g, DefaultValidationLimits())
	if !errors.Is(err, model.ErrCycleDetected) {
		t.Fatalf("expected ErrCycleDetected, got %v", err)
	}
	var ce *CycleError
	if !errors.As(err, &ce) || len(ce.Path) < 3 {
		t.Fatalf("expected CycleError with path, got %v", err)
	}
}

func TestPlannerWavesAndCriticalPath(t *testing.T) {
	t.Parallel()
	g := buildSampleDiamondDAG(t)
	plan, err := BuildPlan(g)
	if err != nil {
		t.Fatalf("BuildPlan failed: %v", err)
	}
	// Critical path: extract (5s) -> transform_a (12s) -> load (3s) = 20s.
	if plan.TotalDuration != 20*time.Second {
		t.Fatalf("TotalDuration = %v, want 20s", plan.TotalDuration)
	}
	if len(plan.Waves) != 3 {
		t.Fatalf("Waves count = %d, want 3", len(plan.Waves))
	}
	if !plan.Timings["transform_a"].IsCritical {
		t.Fatal("expected transform_a to be on critical path")
	}
	if plan.Timings["transform_b"].Slack != 8*time.Second {
		t.Fatalf("transform_b slack = %v, want 8s", plan.Timings["transform_b"].Slack)
	}
	if len(plan.CriticalPath) != 3 || plan.CriticalPath[1] != "transform_a" {
		t.Fatalf("unexpected critical path: %v", plan.CriticalPath)
	}
}

func TestNextReadyNodesWithConditionsAndFailureBranch(t *testing.T) {
	t.Parallel()
	g := NewWorkflowDAG("wf-cond", "tenant-1")
	_ = g.AddNode(NodeSpec{Key: "build", Priority: model.PriorityNormal})
	_ = g.AddNode(NodeSpec{Key: "deploy", Priority: model.PriorityHigh})
	_ = g.AddNode(NodeSpec{Key: "alert", Priority: model.PriorityCritical})
	_ = g.AddNode(NodeSpec{Key: "cleanup", Priority: model.PriorityLow, AllowSkipped: true})

	_ = g.AddEdge(Edge{From: "build", To: "deploy", Mode: DepOnSuccess, Condition: `env == "prod" && retries < 2`})
	_ = g.AddEdge(Edge{From: "build", To: "alert", Mode: DepOnFailure})
	_ = g.AddEdge(Edge{From: "deploy", To: "cleanup", Mode: DepOnCompletion})

	outcomes := map[string]NodeOutcome{
		"build": {
			State:   model.JobStateSucceeded,
			Retries: 1,
			Vars:    map[string]any{"env": "staging"},
		},
	}
	ready, skipped, err := NextReadyNodes(g, outcomes)
	if err != nil {
		t.Fatalf("NextReadyNodes failed: %v", err)
	}
	if len(ready) != 0 {
		t.Fatalf("expected no ready nodes when condition false, got %v", ready)
	}
	if len(skipped) != 2 {
		t.Fatalf("expected [alert deploy] skipped, got %v", skipped)
	}

	// Mark deploy skipped -> cleanup has AllowSkipped=true so it becomes ready.
	outcomes["deploy"] = NodeOutcome{Skipped: true}
	outcomes["alert"] = NodeOutcome{Skipped: true}
	ready, _, err = NextReadyNodes(g, outcomes)
	if err != nil {
		t.Fatalf("NextReadyNodes second pass failed: %v", err)
	}
	if len(ready) != 1 || ready[0] != "cleanup" {
		t.Fatalf("expected [cleanup] ready, got %v", ready)
	}
}

func TestPredicateParserAndEvaluation(t *testing.T) {
	t.Parallel()
	expr, err := ParsePredicate(`(status == "succeeded" && retries <= 2) || (urgent == true && !(tier == "free"))`)
	if err != nil {
		t.Fatalf("ParsePredicate failed: %v", err)
	}

	ok, err := expr.Eval(map[string]any{"status": "succeeded", "retries": 2, "urgent": false, "tier": "free"})
	if err != nil || !ok {
		t.Fatalf("expected true, got (%v, %v)", ok, err)
	}
	ok, err = expr.Eval(map[string]any{"status": "failed", "retries": 5, "urgent": true, "tier": "enterprise"})
	if err != nil || !ok {
		t.Fatalf("expected true via right branch, got (%v, %v)", ok, err)
	}
	ok, err = expr.Eval(map[string]any{"status": "failed", "retries": 5, "urgent": true, "tier": "free"})
	if err != nil || ok {
		t.Fatalf("expected false, got (%v, %v)", ok, err)
	}

	if _, err := ParsePredicate(`status == "unterminated`); err == nil {
		t.Fatal("expected syntax error for unterminated string")
	}
}

func TestSubgraphAndAncestors(t *testing.T) {
	t.Parallel()
	g := buildSampleDiamondDAG(t)
	anc := g.Ancestors("load")
	if len(anc) != 3 {
		t.Fatalf("Ancestors(load) = %v, want 3 nodes", anc)
	}
	desc := g.Descendants("extract")
	if len(desc) != 3 {
		t.Fatalf("Descendants(extract) = %v, want 3 nodes", desc)
	}
	sub, err := g.Subgraph([]string{"extract", "transform_a"})
	if err != nil {
		t.Fatalf("Subgraph failed: %v", err)
	}
	st := sub.Stats()
	if st.NodeCount != 2 || st.EdgeCount != 1 {
		t.Fatalf("unexpected subgraph stats: %+v", st)
	}
}

func TestDiffDAGsBlastRadius(t *testing.T) {
	t.Parallel()
	v1 := buildSampleDiamondDAG(t)
	v2 := v1.Clone()

	// Modify transform_a cost and add a new sink audit node after load.
	modSpec, _ := v2.Node("transform_a")
	modSpec.CostUnits = 10
	v2.nodes["transform_a"] = modSpec
	if err := v2.AddNode(NodeSpec{Key: "audit", Priority: model.PriorityLow, CostUnits: 1}); err != nil {
		t.Fatalf("AddNode audit failed: %v", err)
	}
	if err := v2.AddEdge(Edge{From: "load", To: "audit", Mode: DepOnCompletion}); err != nil {
		t.Fatalf("AddEdge load->audit failed: %v", err)
	}

	diff := DiffDAGs(v1, v2)
	if diff.IsEmpty() {
		t.Fatal("expected non-empty DAG diff")
	}
	if len(diff.ModifiedNodes) != 1 || diff.ModifiedNodes[0] != "transform_a" {
		t.Fatalf("ModifiedNodes = %v, want [transform_a]", diff.ModifiedNodes)
	}
	if len(diff.AddedNodes) != 1 || diff.AddedNodes[0] != "audit" {
		t.Fatalf("AddedNodes = %v, want [audit]", diff.AddedNodes)
	}
	// Blast radius of modifying transform_a + adding audit includes transform_a, load, audit (NOT extract or transform_b).
	if len(diff.ImpactedNodes) != 3 {
		t.Fatalf("ImpactedNodes = %v, want [audit load transform_a]", diff.ImpactedNodes)
	}
}
""",
    'internal/dag/graph.go': r"""package dag

import (
	"fmt"
	"sort"
	"strings"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

// DependencyMode specifies under what upstream outcome a downstream edge activates.
type DependencyMode string

const (
	DepOnSuccess    DependencyMode = "on_success"
	DepOnCompletion DependencyMode = "on_completion"
	DepOnFailure    DependencyMode = "on_failure"
)

// Valid reports whether the dependency mode is recognized.
func (d DependencyMode) Valid() bool {
	switch d {
	case DepOnSuccess, DepOnCompletion, DepOnFailure:
		return true
	default:
		return false
	}
}

// NodeSpec defines a single workflow task vertex in a DAG.
type NodeSpec struct {
	Key            string            `json:"key"`
	Priority       model.Priority    `json:"priority"`
	EstimatedRun   time.Duration     `json:"estimated_run"`
	Timeout        time.Duration     `json:"timeout"`
	CostUnits      int               `json:"cost_units"`
	Labels         map[string]string `json:"labels,omitempty"`
	AllowSkipped   bool              `json:"allow_skipped"`
	IdempotencyKey string            `json:"idempotency_key,omitempty"`
}

// Clone returns a deep copy of NodeSpec.
func (n NodeSpec) Clone() NodeSpec {
	cp := n
	if n.Labels != nil {
		cp.Labels = make(map[string]string, len(n.Labels))
		for k, v := range n.Labels {
			cp.Labels[k] = v
		}
	}
	return cp
}

// Edge represents a directed dependency from From -> To with an optional conditional predicate.
type Edge struct {
	From      string         `json:"from"`
	To        string         `json:"to"`
	Mode      DependencyMode `json:"mode"`
	Condition string         `json:"condition,omitempty"`
}

// GraphStats summarizes structural metrics of a WorkflowDAG.
type GraphStats struct {
	NodeCount int `json:"node_count"`
	EdgeCount int `json:"edge_count"`
	RootCount int `json:"root_count"`
	SinkCount int `json:"sink_count"`
	MaxFanIn  int `json:"max_fan_in"`
	MaxFanOut int `json:"max_fan_out"`
	TotalCost int `json:"total_cost"`
}

// WorkflowDAG stores directed workflow vertices and dependency edges.
type WorkflowDAG struct {
	ID       model.WorkflowID
	TenantID model.TenantID
	nodes    map[string]NodeSpec
	outgoing map[string][]Edge
	incoming map[string][]Edge
}

// NewWorkflowDAG initializes an empty workflow graph.
func NewWorkflowDAG(id model.WorkflowID, tenantID model.TenantID) *WorkflowDAG {
	return &WorkflowDAG{
		ID:       id,
		TenantID: tenantID,
		nodes:    make(map[string]NodeSpec),
		outgoing: make(map[string][]Edge),
		incoming: make(map[string][]Edge),
	}
}

// AddNode inserts a unique node into the DAG.
func (g *WorkflowDAG) AddNode(spec NodeSpec) error {
	if strings.TrimSpace(spec.Key) == "" {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "dag node key is required")
	}
	if _, exists := g.nodes[spec.Key]; exists {
		return model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("duplicate dag node %q", spec.Key))
	}
	if spec.CostUnits <= 0 {
		spec.CostUnits = 1
	}
	if spec.EstimatedRun < 0 {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "estimated_run must be non-negative")
	}
	g.nodes[spec.Key] = spec.Clone()
	return nil
}

// AddEdge connects an existing parent node to an existing child node.
func (g *WorkflowDAG) AddEdge(edge Edge) error {
	if strings.TrimSpace(edge.From) == "" || strings.TrimSpace(edge.To) == "" {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "edge endpoints are required")
	}
	if edge.Mode == "" {
		edge.Mode = DepOnSuccess
	}
	if !edge.Mode.Valid() {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("invalid dependency mode %q", edge.Mode))
	}
	if _, ok := g.nodes[edge.From]; !ok {
		return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("edge source node %q not found", edge.From))
	}
	if _, ok := g.nodes[edge.To]; !ok {
		return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("edge target node %q not found", edge.To))
	}
	for _, existing := range g.outgoing[edge.From] {
		if existing.To == edge.To {
			return model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("duplicate edge %s -> %s", edge.From, edge.To))
		}
	}
	g.outgoing[edge.From] = append(g.outgoing[edge.From], edge)
	g.incoming[edge.To] = append(g.incoming[edge.To], edge)
	return nil
}

// Node retrieves a cloned NodeSpec by key.
func (g *WorkflowDAG) Node(key string) (NodeSpec, bool) {
	n, ok := g.nodes[key]
	if !ok {
		return NodeSpec{}, false
	}
	return n.Clone(), true
}

// NodeKeys returns all node keys sorted lexicographically.
func (g *WorkflowDAG) NodeKeys() []string {
	keys := make([]string, 0, len(g.nodes))
	for k := range g.nodes {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

// Outgoing returns a sorted slice of outgoing edges from node key.
func (g *WorkflowDAG) Outgoing(key string) []Edge {
	edges := g.outgoing[key]
	if len(edges) == 0 {
		return nil
	}
	out := make([]Edge, len(edges))
	copy(out, edges)
	sort.Slice(out, func(i, j int) bool {
		return out[i].To < out[j].To
	})
	return out
}

// Incoming returns a sorted slice of incoming edges to node key.
func (g *WorkflowDAG) Incoming(key string) []Edge {
	edges := g.incoming[key]
	if len(edges) == 0 {
		return nil
	}
	out := make([]Edge, len(edges))
	copy(out, edges)
	sort.Slice(out, func(i, j int) bool {
		return out[i].From < out[j].From
	})
	return out
}

// Roots returns all nodes with zero incoming dependencies, sorted by key.
func (g *WorkflowDAG) Roots() []string {
	var roots []string
	for k := range g.nodes {
		if len(g.incoming[k]) == 0 {
			roots = append(roots, k)
		}
	}
	sort.Strings(roots)
	return roots
}

// Sinks returns all nodes with zero outgoing dependencies, sorted by key.
func (g *WorkflowDAG) Sinks() []string {
	var sinks []string
	for k := range g.nodes {
		if len(g.outgoing[k]) == 0 {
			sinks = append(sinks, k)
		}
	}
	sort.Strings(sinks)
	return sinks
}

// Ancestors returns all transitive upstream node keys for key in sorted order.
func (g *WorkflowDAG) Ancestors(key string) []string {
	visited := make(map[string]bool)
	queue := []string{key}
	for len(queue) > 0 {
		cur := queue[0]
		queue = queue[1:]
		for _, e := range g.incoming[cur] {
			if !visited[e.From] {
				visited[e.From] = true
				queue = append(queue, e.From)
			}
		}
	}
	out := make([]string, 0, len(visited))
	for k := range visited {
		out = append(out, k)
	}
	sort.Strings(out)
	return out
}

// Descendants returns all transitive downstream node keys for key in sorted order.
func (g *WorkflowDAG) Descendants(key string) []string {
	visited := make(map[string]bool)
	queue := []string{key}
	for len(queue) > 0 {
		cur := queue[0]
		queue = queue[1:]
		for _, e := range g.outgoing[cur] {
			if !visited[e.To] {
				visited[e.To] = true
				queue = append(queue, e.To)
			}
		}
	}
	out := make([]string, 0, len(visited))
	for k := range visited {
		out = append(out, k)
	}
	sort.Strings(out)
	return out
}

// Subgraph extracts a new WorkflowDAG induced by the selected subset of node keys.
func (g *WorkflowDAG) Subgraph(selected []string) (*WorkflowDAG, error) {
	sub := NewWorkflowDAG(g.ID, g.TenantID)
	keep := make(map[string]bool, len(selected))
	for _, k := range selected {
		n, ok := g.nodes[k]
		if !ok {
			return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("subgraph node %q not found", k))
		}
		if !keep[k] {
			keep[k] = true
			if err := sub.AddNode(n); err != nil {
				return nil, err
			}
		}
	}
	for _, k := range sub.NodeKeys() {
		for _, e := range g.Outgoing(k) {
			if keep[e.To] {
				if err := sub.AddEdge(e); err != nil {
					return nil, err
				}
			}
		}
	}
	return sub, nil
}

// Clone constructs a deep independent copy of the WorkflowDAG.
func (g *WorkflowDAG) Clone() *WorkflowDAG {
	cp := NewWorkflowDAG(g.ID, g.TenantID)
	for _, k := range g.NodeKeys() {
		_ = cp.AddNode(g.nodes[k])
	}
	for _, k := range g.NodeKeys() {
		for _, e := range g.Outgoing(k) {
			_ = cp.AddEdge(e)
		}
	}
	return cp
}

// Stats calculates structural graph statistics.
func (g *WorkflowDAG) Stats() GraphStats {
	stats := GraphStats{
		NodeCount: len(g.nodes),
	}
	for k, n := range g.nodes {
		stats.TotalCost += n.CostUnits
		inDeg := len(g.incoming[k])
		outDeg := len(g.outgoing[k])
		stats.EdgeCount += outDeg
		if inDeg == 0 {
			stats.RootCount++
		}
		if outDeg == 0 {
			stats.SinkCount++
		}
		if inDeg > stats.MaxFanIn {
			stats.MaxFanIn = inDeg
		}
		if outDeg > stats.MaxFanOut {
			stats.MaxFanOut = outDeg
		}
	}
	return stats
}

// GraphDiff describes structural changes between two versions of a WorkflowDAG
// along with the transitive downstream blast radius of modified nodes.
type GraphDiff struct {
	AddedNodes    []string `json:"added_nodes,omitempty"`
	RemovedNodes  []string `json:"removed_nodes,omitempty"`
	ModifiedNodes []string `json:"modified_nodes,omitempty"`
	AddedEdges    []Edge   `json:"added_edges,omitempty"`
	RemovedEdges  []Edge   `json:"removed_edges,omitempty"`
	ImpactedNodes []string `json:"impacted_nodes,omitempty"`
}

// IsEmpty reports whether no structural differences were found.
func (d GraphDiff) IsEmpty() bool {
	return len(d.AddedNodes) == 0 &&
		len(d.RemovedNodes) == 0 &&
		len(d.ModifiedNodes) == 0 &&
		len(d.AddedEdges) == 0 &&
		len(d.RemovedEdges) == 0
}

// DiffDAGs compares prev and next workflow graphs and computes the blast radius in next.
func DiffDAGs(prev, next *WorkflowDAG) GraphDiff {
	var diff GraphDiff
	if prev == nil && next == nil {
		return diff
	}
	if prev == nil {
		diff.AddedNodes = next.NodeKeys()
		diff.ImpactedNodes = next.NodeKeys()
		for _, k := range next.NodeKeys() {
			diff.AddedEdges = append(diff.AddedEdges, next.Outgoing(k)...)
		}
		return diff
	}
	if next == nil {
		diff.RemovedNodes = prev.NodeKeys()
		for _, k := range prev.NodeKeys() {
			diff.RemovedEdges = append(diff.RemovedEdges, prev.Outgoing(k)...)
		}
		return diff
	}

	impactedSet := make(map[string]bool)
	for _, k := range next.NodeKeys() {
		newSpec := next.nodes[k]
		oldSpec, existed := prev.nodes[k]
		if !existed {
			diff.AddedNodes = append(diff.AddedNodes, k)
			impactedSet[k] = true
			continue
		}
		if !nodeSpecEqual(oldSpec, newSpec) {
			diff.ModifiedNodes = append(diff.ModifiedNodes, k)
			impactedSet[k] = true
		}
	}
	for _, k := range prev.NodeKeys() {
		if _, exists := next.nodes[k]; !exists {
			diff.RemovedNodes = append(diff.RemovedNodes, k)
		}
	}

	prevEdges := indexEdges(prev)
	nextEdges := indexEdges(next)
	for key, e := range nextEdges {
		oldEdge, ok := prevEdges[key]
		if !ok || oldEdge != e {
			diff.AddedEdges = append(diff.AddedEdges, e)
			impactedSet[e.To] = true
		}
	}
	for key, e := range prevEdges {
		newEdge, ok := nextEdges[key]
		if !ok || newEdge != e {
			diff.RemovedEdges = append(diff.RemovedEdges, e)
			if _, stillPresent := next.nodes[e.To]; stillPresent {
				impactedSet[e.To] = true
			}
		}
	}

	sortEdges(diff.AddedEdges)
	sortEdges(diff.RemovedEdges)

	// Expand impacted set to all transitive descendants in next.
	seeds := make([]string, 0, len(impactedSet))
	for k := range impactedSet {
		seeds = append(seeds, k)
	}
	for _, seed := range seeds {
		for _, desc := range next.Descendants(seed) {
			impactedSet[desc] = true
		}
	}
	diff.ImpactedNodes = make([]string, 0, len(impactedSet))
	for k := range impactedSet {
		diff.ImpactedNodes = append(diff.ImpactedNodes, k)
	}
	sort.Strings(diff.ImpactedNodes)
	return diff
}

func nodeSpecEqual(a, b NodeSpec) bool {
	if a.Key != b.Key ||
		a.Priority != b.Priority ||
		a.EstimatedRun != b.EstimatedRun ||
		a.Timeout != b.Timeout ||
		a.CostUnits != b.CostUnits ||
		a.AllowSkipped != b.AllowSkipped ||
		a.IdempotencyKey != b.IdempotencyKey ||
		len(a.Labels) != len(b.Labels) {
		return false
	}
	for k, v := range a.Labels {
		if b.Labels[k] != v {
			return false
		}
	}
	return true
}

func indexEdges(g *WorkflowDAG) map[string]Edge {
	out := make(map[string]Edge)
	for _, k := range g.NodeKeys() {
		for _, e := range g.Outgoing(k) {
			out[e.From+"\x00"+e.To] = e
		}
	}
	return out
}

func sortEdges(edges []Edge) {
	sort.Slice(edges, func(i, j int) bool {
		if edges[i].From != edges[j].From {
			return edges[i].From < edges[j].From
		}
		return edges[i].To < edges[j].To
	})
}
""",
    'internal/dag/planner.go': r"""package dag

import (
	"fmt"
	"sort"
	"strings"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

// ExecutionWave groups mutually independent nodes scheduled at the same topological depth.
type ExecutionWave struct {
	Level int      `json:"level"`
	Nodes []string `json:"nodes"`
}

// NodeTiming holds Critical Path Method (CPM) scheduling estimates for a DAG node.
type NodeTiming struct {
	Key            string        `json:"key"`
	Wave           int           `json:"wave"`
	Duration       time.Duration `json:"duration"`
	EarliestStart  time.Duration `json:"earliest_start"`
	EarliestFinish time.Duration `json:"earliest_finish"`
	LatestStart    time.Duration `json:"latest_start"`
	LatestFinish   time.Duration `json:"latest_finish"`
	Slack          time.Duration `json:"slack"`
	IsCritical     bool          `json:"is_critical"`
}

// ExecutionPlan summarizes deterministic topological ordering, execution waves, and critical path analysis.
type ExecutionPlan struct {
	Order         []string              `json:"order"`
	Waves         []ExecutionWave       `json:"waves"`
	Timings       map[string]NodeTiming `json:"timings"`
	CriticalPath  []string              `json:"critical_path"`
	TotalDuration time.Duration         `json:"total_duration"`
}

// TopologicalOrder returns a deterministic Kahn topological sort breaking ties by
// priority descending, then node key ascending.
func TopologicalOrder(g *WorkflowDAG) ([]string, error) {
	if g == nil {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "workflow dag is nil")
	}
	inDegree := make(map[string]int, len(g.nodes))
	ready := make([]string, 0, len(g.nodes))

	for _, key := range g.NodeKeys() {
		deg := len(g.incoming[key])
		inDegree[key] = deg
		if deg == 0 {
			ready = append(ready, key)
		}
	}

	sortReady := func(list []string) {
		sort.Slice(list, func(i, j int) bool {
			ni := g.nodes[list[i]]
			nj := g.nodes[list[j]]
			if ni.Priority != nj.Priority {
				return ni.Priority > nj.Priority
			}
			return list[i] < list[j]
		})
	}
	sortReady(ready)

	order := make([]string, 0, len(g.nodes))
	for len(ready) > 0 {
		cur := ready[0]
		ready = ready[1:]
		order = append(order, cur)

		added := false
		for _, e := range g.Outgoing(cur) {
			inDegree[e.To]--
			if inDegree[e.To] == 0 {
				ready = append(ready, e.To)
				added = true
			}
		}
		if added {
			sortReady(ready)
		}
	}

	if len(order) != len(g.nodes) {
		cycle := DetectCycle(g)
		return nil, &CycleError{Path: cycle}
	}
	return order, nil
}

// BuildPlan computes topological order, parallel execution waves, and CPM slack/critical path.
func BuildPlan(g *WorkflowDAG) (*ExecutionPlan, error) {
	order, err := TopologicalOrder(g)
	if err != nil {
		return nil, err
	}

	waveOf := make(map[string]int, len(order))
	timings := make(map[string]NodeTiming, len(order))
	maxWave := 0
	var makespan time.Duration

	// Forward pass: compute wave level, EarliestStart, EarliestFinish.
	for _, key := range order {
		spec := g.nodes[key]
		var es time.Duration
		level := 0
		for _, inEdge := range g.incoming[key] {
			parentTiming := timings[inEdge.From]
			if parentTiming.EarliestFinish > es {
				es = parentTiming.EarliestFinish
			}
			if waveOf[inEdge.From]+1 > level {
				level = waveOf[inEdge.From] + 1
			}
		}
		ef := es + spec.EstimatedRun
		waveOf[key] = level
		if level > maxWave {
			maxWave = level
		}
		if ef > makespan {
			makespan = ef
		}
		timings[key] = NodeTiming{
			Key:            key,
			Wave:           level,
			Duration:       spec.EstimatedRun,
			EarliestStart:  es,
			EarliestFinish: ef,
		}
	}

	// Backward pass: compute LatestFinish, LatestStart, Slack, and criticality.
	for i := len(order) - 1; i >= 0; i-- {
		key := order[i]
		t := timings[key]
		outs := g.outgoing[key]
		if len(outs) == 0 {
			t.LatestFinish = makespan
		} else {
			lf := makespan
			for idx, outEdge := range outs {
				child := timings[outEdge.To]
				if idx == 0 || child.LatestStart < lf {
					lf = child.LatestStart
				}
			}
			t.LatestFinish = lf
		}
		t.LatestStart = t.LatestFinish - t.Duration
		t.Slack = t.LatestStart - t.EarliestStart
		t.IsCritical = t.Slack == 0
		timings[key] = t
	}

	// Group nodes into ordered waves.
	waves := make([]ExecutionWave, maxWave+1)
	for lvl := 0; lvl <= maxWave; lvl++ {
		waves[lvl] = ExecutionWave{Level: lvl}
	}
	for _, key := range order {
		lvl := waveOf[key]
		waves[lvl].Nodes = append(waves[lvl].Nodes, key)
	}
	for lvl := range waves {
		sort.Slice(waves[lvl].Nodes, func(i, j int) bool {
			ni := g.nodes[waves[lvl].Nodes[i]]
			nj := g.nodes[waves[lvl].Nodes[j]]
			if ni.Priority != nj.Priority {
				return ni.Priority > nj.Priority
			}
			return waves[lvl].Nodes[i] < waves[lvl].Nodes[j]
		})
	}

	criticalPath := extractCriticalPath(g, timings, makespan)

	return &ExecutionPlan{
		Order:         order,
		Waves:         waves,
		Timings:       timings,
		CriticalPath:  criticalPath,
		TotalDuration: makespan,
	}, nil
}

func extractCriticalPath(g *WorkflowDAG, timings map[string]NodeTiming, makespan time.Duration) []string {
	var bestStart string
	for _, r := range g.Roots() {
		if timings[r].IsCritical {
			bestStart = r
			break
		}
	}
	if bestStart == "" {
		return nil
	}
	path := []string{bestStart}
	cur := bestStart
	for {
		outs := g.Outgoing(cur)
		if len(outs) == 0 {
			break
		}
		nextCritical := ""
		for _, e := range outs {
			ct := timings[e.To]
			if ct.IsCritical && ct.EarliestStart == timings[cur].EarliestFinish {
				nextCritical = e.To
				break
			}
		}
		if nextCritical == "" {
			break
		}
		path = append(path, nextCritical)
		cur = nextCritical
		if timings[cur].EarliestFinish == makespan && len(g.outgoing[cur]) == 0 {
			break
		}
	}
	return path
}

// NodeOutcome describes the runtime completion status of a DAG vertex for dynamic readiness checks.
type NodeOutcome struct {
	State   model.JobState
	Skipped bool
	Retries int
	Vars    map[string]any
}

// NextReadyNodes determines which unscheduled nodes are eligible to run and which should be skipped
// given current upstream outcomes and edge predicate contexts.
func NextReadyNodes(g *WorkflowDAG, outcomes map[string]NodeOutcome) (ready []string, skipped []string, err error) {
	if g == nil {
		return nil, nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "workflow dag is nil")
	}

	for _, key := range g.NodeKeys() {
		if _, doneOrRunning := outcomes[key]; doneOrRunning {
			continue
		}
		spec := g.nodes[key]
		inEdges := g.Incoming(key)
		if len(inEdges) == 0 {
			ready = append(ready, key)
			continue
		}

		allParentsSettled := true
		canRun := true

		for _, e := range inEdges {
			parentOut, exists := outcomes[e.From]
			if !exists || (!parentOut.State.IsTerminal() && !parentOut.Skipped) {
				allParentsSettled = false
				break
			}

			satisfied, evalErr := edgeSatisfied(e, parentOut, spec.AllowSkipped)
			if evalErr != nil {
				return nil, nil, fmt.Errorf("evaluate edge %s->%s: %w", e.From, e.To, evalErr)
			}
			if !satisfied {
				canRun = false
			}
		}

		if !allParentsSettled {
			continue
		}
		if canRun {
			ready = append(ready, key)
		} else {
			skipped = append(skipped, key)
		}
	}

	sort.Slice(ready, func(i, j int) bool {
		ni := g.nodes[ready[i]]
		nj := g.nodes[ready[j]]
		if ni.Priority != nj.Priority {
			return ni.Priority > nj.Priority
		}
		return ready[i] < ready[j]
	})
	sort.Strings(skipped)
	return ready, skipped, nil
}

func edgeSatisfied(e Edge, parent NodeOutcome, allowSkipped bool) (bool, error) {
	if parent.Skipped {
		return allowSkipped, nil
	}
	modeOK := false
	switch e.Mode {
	case DepOnSuccess, "":
		modeOK = parent.State == model.JobStateSucceeded
	case DepOnFailure:
		modeOK = parent.State == model.JobStateDeadLettered || parent.State == model.JobStateFailed || parent.State == model.JobStateCancelled
	case DepOnCompletion:
		modeOK = parent.State.IsTerminal()
	}
	if !modeOK {
		return false, nil
	}
	if strings.TrimSpace(e.Condition) == "" {
		return true, nil
	}

	expr, err := ParsePredicate(e.Condition)
	if err != nil {
		return false, err
	}
	env := make(map[string]any, len(parent.Vars)+2)
	for k, v := range parent.Vars {
		env[k] = v
	}
	env["status"] = string(parent.State)
	env["retries"] = parent.Retries
	return expr.Eval(env)
}
""",
    'internal/dag/predicate.go': r"""package dag

import (
	"fmt"
	"strconv"
	"strings"
	"unicode"
)

type tokenKind int

const (
	tokEOF tokenKind = iota
	tokIdent
	tokString
	tokInt
	tokBool
	tokLParen
	tokRParen
	tokAnd
	tokOr
	tokNot
	tokEQ
	tokNEQ
	tokLT
	tokLTE
	tokGT
	tokGTE
)

type token struct {
	kind tokenKind
	lit  string
	pos  int
}

func tokenizePredicate(src string) ([]token, error) {
	var tokens []token
	i := 0
	for i < len(src) {
		ch := src[i]
		if unicode.IsSpace(rune(ch)) {
			i++
			continue
		}
		switch ch {
		case '(':
			tokens = append(tokens, token{kind: tokLParen, lit: "(", pos: i})
			i++
		case ')':
			tokens = append(tokens, token{kind: tokRParen, lit: ")", pos: i})
			i++
		case '&':
			if i+1 < len(src) && src[i+1] == '&' {
				tokens = append(tokens, token{kind: tokAnd, lit: "&&", pos: i})
				i += 2
			} else {
				return nil, fmt.Errorf("unexpected '&' at pos %d", i)
			}
		case '|':
			if i+1 < len(src) && src[i+1] == '|' {
				tokens = append(tokens, token{kind: tokOr, lit: "||", pos: i})
				i += 2
			} else {
				return nil, fmt.Errorf("unexpected '|' at pos %d", i)
			}
		case '!':
			if i+1 < len(src) && src[i+1] == '=' {
				tokens = append(tokens, token{kind: tokNEQ, lit: "!=", pos: i})
				i += 2
			} else {
				tokens = append(tokens, token{kind: tokNot, lit: "!", pos: i})
				i++
			}
		case '=':
			if i+1 < len(src) && src[i+1] == '=' {
				tokens = append(tokens, token{kind: tokEQ, lit: "==", pos: i})
				i += 2
			} else {
				return nil, fmt.Errorf("unexpected '=' at pos %d (use '==')", i)
			}
		case '<':
			if i+1 < len(src) && src[i+1] == '=' {
				tokens = append(tokens, token{kind: tokLTE, lit: "<=", pos: i})
				i += 2
			} else {
				tokens = append(tokens, token{kind: tokLT, lit: "<", pos: i})
				i++
			}
		case '>':
			if i+1 < len(src) && src[i+1] == '=' {
				tokens = append(tokens, token{kind: tokGTE, lit: ">=", pos: i})
				i += 2
			} else {
				tokens = append(tokens, token{kind: tokGT, lit: ">", pos: i})
				i++
			}
		case '"', '\'':
			quote := ch
			start := i
			i++
			var sb strings.Builder
			closed := false
			for i < len(src) {
				if src[i] == '\\' && i+1 < len(src) {
					i++
					sb.WriteByte(src[i])
					i++
					continue
				}
				if src[i] == quote {
					closed = true
					i++
					break
				}
				sb.WriteByte(src[i])
				i++
			}
			if !closed {
				return nil, fmt.Errorf("unterminated string literal at pos %d", start)
			}
			tokens = append(tokens, token{kind: tokString, lit: sb.String(), pos: start})
		default:
			if ch == '-' || unicode.IsDigit(rune(ch)) {
				start := i
				if ch == '-' {
					i++
				}
				digits := 0
				for i < len(src) && unicode.IsDigit(rune(src[i])) {
					i++
					digits++
				}
				if digits == 0 {
					return nil, fmt.Errorf("invalid number at pos %d", start)
				}
				tokens = append(tokens, token{kind: tokInt, lit: src[start:i], pos: start})
			} else if unicode.IsLetter(rune(ch)) || ch == '_' {
				start := i
				for i < len(src) && (unicode.IsLetter(rune(src[i])) || unicode.IsDigit(rune(src[i])) || src[i] == '_' || src[i] == '.') {
					i++
				}
				word := src[start:i]
				if word == "true" || word == "false" {
					tokens = append(tokens, token{kind: tokBool, lit: word, pos: start})
				} else {
					tokens = append(tokens, token{kind: tokIdent, lit: word, pos: start})
				}
			} else {
				return nil, fmt.Errorf("unexpected character %q at pos %d", ch, i)
			}
		}
	}
	tokens = append(tokens, token{kind: tokEOF, pos: len(src)})
	return tokens, nil
}

// Predicate represents a compiled conditional edge expression AST.
type Predicate struct {
	root exprNode
}

type exprNode interface {
	eval(env map[string]any) (any, error)
}

type literalExpr struct{ val any }

func (l literalExpr) eval(_ map[string]any) (any, error) { return l.val, nil }

type identExpr struct{ name string }

func (id identExpr) eval(env map[string]any) (any, error) {
	v, ok := env[id.name]
	if !ok {
		return nil, nil
	}
	return v, nil
}

type unaryNotExpr struct{ inner exprNode }

func (u unaryNotExpr) eval(env map[string]any) (any, error) {
	v, err := u.inner.eval(env)
	if err != nil {
		return nil, err
	}
	b, ok := v.(bool)
	if !ok {
		return nil, fmt.Errorf("operator '!' requires boolean operand, got %T", v)
	}
	return !b, nil
}

type binaryExpr struct {
	op    tokenKind
	left  exprNode
	right exprNode
}

func (b binaryExpr) eval(env map[string]any) (any, error) {
	switch b.op {
	case tokAnd:
		lv, err := b.left.eval(env)
		if err != nil {
			return nil, err
		}
		lb, ok := lv.(bool)
		if !ok {
			return nil, fmt.Errorf("operator '&&' requires boolean left operand, got %T", lv)
		}
		if !lb {
			return false, nil
		}
		rv, err := b.right.eval(env)
		if err != nil {
			return nil, err
		}
		rb, ok := rv.(bool)
		if !ok {
			return nil, fmt.Errorf("operator '&&' requires boolean right operand, got %T", rv)
		}
		return rb, nil
	case tokOr:
		lv, err := b.left.eval(env)
		if err != nil {
			return nil, err
		}
		lb, ok := lv.(bool)
		if !ok {
			return nil, fmt.Errorf("operator '||' requires boolean left operand, got %T", lv)
		}
		if lb {
			return true, nil
		}
		rv, err := b.right.eval(env)
		if err != nil {
			return nil, err
		}
		rb, ok := rv.(bool)
		if !ok {
			return nil, fmt.Errorf("operator '||' requires boolean right operand, got %T", rv)
		}
		return rb, nil
	default:
		lv, err := b.left.eval(env)
		if err != nil {
			return nil, err
		}
		rv, err := b.right.eval(env)
		if err != nil {
			return nil, err
		}
		return evalComparison(b.op, lv, rv)
	}
}

func toInt64(v any) (int64, bool) {
	switch n := v.(type) {
	case int:
		return int64(n), true
	case int64:
		return n, true
	case int32:
		return int64(n), true
	case uint64:
		return int64(n), true
	default:
		return 0, false
	}
}

func evalComparison(op tokenKind, lv, rv any) (bool, error) {
	if op == tokEQ || op == tokNEQ {
		eq := valuesEqual(lv, rv)
		if op == tokEQ {
			return eq, nil
		}
		return !eq, nil
	}
	li, lok := toInt64(lv)
	ri, rok := toInt64(rv)
	if !lok || !rok {
		return false, fmt.Errorf("ordering comparison requires integer operands, got %T and %T", lv, rv)
	}
	switch op {
	case tokLT:
		return li < ri, nil
	case tokLTE:
		return li <= ri, nil
	case tokGT:
		return li > ri, nil
	case tokGTE:
		return li >= ri, nil
	default:
		return false, fmt.Errorf("unsupported comparison operator")
	}
}

func valuesEqual(a, b any) bool {
	if ai, aok := toInt64(a); aok {
		if bi, bok := toInt64(b); bok {
			return ai == bi
		}
	}
	return a == b
}

type predParser struct {
	tokens []token
	pos    int
}

func (p *predParser) peek() token {
	return p.tokens[p.pos]
}

func (p *predParser) next() token {
	t := p.tokens[p.pos]
	if p.pos < len(p.tokens)-1 {
		p.pos++
	}
	return t
}

func (p *predParser) parseOr() (exprNode, error) {
	left, err := p.parseAnd()
	if err != nil {
		return nil, err
	}
	for p.peek().kind == tokOr {
		op := p.next().kind
		right, err := p.parseAnd()
		if err != nil {
			return nil, err
		}
		left = binaryExpr{op: op, left: left, right: right}
	}
	return left, nil
}

func (p *predParser) parseAnd() (exprNode, error) {
	left, err := p.parseUnary()
	if err != nil {
		return nil, err
	}
	for p.peek().kind == tokAnd {
		op := p.next().kind
		right, err := p.parseUnary()
		if err != nil {
			return nil, err
		}
		left = binaryExpr{op: op, left: left, right: right}
	}
	return left, nil
}

func (p *predParser) parseUnary() (exprNode, error) {
	if p.peek().kind == tokNot {
		p.next()
		inner, err := p.parseUnary()
		if err != nil {
			return nil, err
		}
		return unaryNotExpr{inner: inner}, nil
	}
	return p.parseComparison()
}

func (p *predParser) parseComparison() (exprNode, error) {
	left, err := p.parsePrimary()
	if err != nil {
		return nil, err
	}
	switch p.peek().kind {
	case tokEQ, tokNEQ, tokLT, tokLTE, tokGT, tokGTE:
		op := p.next().kind
		right, err := p.parsePrimary()
		if err != nil {
			return nil, err
		}
		return binaryExpr{op: op, left: left, right: right}, nil
	default:
		return left, nil
	}
}

func (p *predParser) parsePrimary() (exprNode, error) {
	tok := p.next()
	switch tok.kind {
	case tokLParen:
		inner, err := p.parseOr()
		if err != nil {
			return nil, err
		}
		if p.peek().kind != tokRParen {
			return nil, fmt.Errorf("expected ')' at pos %d", p.peek().pos)
		}
		p.next()
		return inner, nil
	case tokString:
		return literalExpr{val: tok.lit}, nil
	case tokInt:
		v, err := strconv.ParseInt(tok.lit, 10, 64)
		if err != nil {
			return nil, fmt.Errorf("parse int %q: %w", tok.lit, err)
		}
		return literalExpr{val: v}, nil
	case tokBool:
		return literalExpr{val: tok.lit == "true"}, nil
	case tokIdent:
		return identExpr{name: tok.lit}, nil
	default:
		return nil, fmt.Errorf("unexpected token %q at pos %d", tok.lit, tok.pos)
	}
}

// ParsePredicate compiles a conditional edge expression string into an executable Predicate.
func ParsePredicate(src string) (*Predicate, error) {
	tokens, err := tokenizePredicate(src)
	if err != nil {
		return nil, err
	}
	p := &predParser{tokens: tokens}
	root, err := p.parseOr()
	if err != nil {
		return nil, err
	}
	if p.peek().kind != tokEOF {
		return nil, fmt.Errorf("unexpected trailing token %q at pos %d", p.peek().lit, p.peek().pos)
	}
	return &Predicate{root: root}, nil
}

// Eval evaluates the compiled predicate against env and enforces a boolean result.
func (pr *Predicate) Eval(env map[string]any) (bool, error) {
	v, err := pr.root.eval(env)
	if err != nil {
		return false, err
	}
	b, ok := v.(bool)
	if !ok {
		return false, fmt.Errorf("predicate evaluated to non-boolean %T", v)
	}
	return b, nil
}
""",
    'internal/dag/validator.go': r"""package dag

import (
	"fmt"
	"strings"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

// ValidationLimits specifies operational guardrails checked before scheduling a workflow DAG.
type ValidationLimits struct {
	MaxNodes          int
	MaxEdges          int
	MaxFanIn          int
	MaxFanOut         int
	MaxDepth          int
	MaxTotalCost      int
	MaxCriticalRun    time.Duration
	RequireSingleRoot bool
}

// DefaultValidationLimits returns sensible production limits for workflow validation.
func DefaultValidationLimits() ValidationLimits {
	return ValidationLimits{
		MaxNodes:       500,
		MaxEdges:       2500,
		MaxFanIn:       64,
		MaxFanOut:      64,
		MaxDepth:       64,
		MaxTotalCost:   50000,
		MaxCriticalRun: 24 * time.Hour,
	}
}

// CycleError reports a cycle detected during DAG validation along with the exact cycle path.
type CycleError struct {
	Path []string
}

// Error implements error.
func (e *CycleError) Error() string {
	return fmt.Sprintf("workflow cycle detected: %s", strings.Join(e.Path, " -> "))
}

// Unwrap allows callers to match CycleError via errors.Is(err, model.ErrCycleDetected).
func (e *CycleError) Unwrap() error {
	return model.ErrCycleDetected
}

// ValidationReport collects non-fatal warnings and fatal violations from Validate.
type ValidationReport struct {
	Valid    bool     `json:"valid"`
	Warnings []string `json:"warnings,omitempty"`
	Errors   []string `json:"errors,omitempty"`
}

// Validate checks acyclicity, predicate syntax, and resource/topology limits on g.
func Validate(g *WorkflowDAG, limits ValidationLimits) (*ValidationReport, error) {
	if g == nil {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "workflow dag is nil")
	}
	report := &ValidationReport{Valid: true}
	var multi model.MultiError

	stats := g.Stats()
	if stats.NodeCount == 0 {
		err := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "workflow dag must contain at least one node")
		report.Errors = append(report.Errors, err.Error())
		multi.Add(err)
	}
	if limits.MaxNodes > 0 && stats.NodeCount > limits.MaxNodes {
		err := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("node count %d exceeds limit %d", stats.NodeCount, limits.MaxNodes))
		report.Errors = append(report.Errors, err.Error())
		multi.Add(err)
	}
	if limits.MaxEdges > 0 && stats.EdgeCount > limits.MaxEdges {
		err := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("edge count %d exceeds limit %d", stats.EdgeCount, limits.MaxEdges))
		report.Errors = append(report.Errors, err.Error())
		multi.Add(err)
	}
	if limits.MaxFanIn > 0 && stats.MaxFanIn > limits.MaxFanIn {
		err := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("max fan-in %d exceeds limit %d", stats.MaxFanIn, limits.MaxFanIn))
		report.Errors = append(report.Errors, err.Error())
		multi.Add(err)
	}
	if limits.MaxFanOut > 0 && stats.MaxFanOut > limits.MaxFanOut {
		err := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("max fan-out %d exceeds limit %d", stats.MaxFanOut, limits.MaxFanOut))
		report.Errors = append(report.Errors, err.Error())
		multi.Add(err)
	}
	if limits.MaxTotalCost > 0 && stats.TotalCost > limits.MaxTotalCost {
		err := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("total cost %d exceeds limit %d", stats.TotalCost, limits.MaxTotalCost))
		report.Errors = append(report.Errors, err.Error())
		multi.Add(err)
	}
	if limits.RequireSingleRoot && stats.RootCount != 1 {
		err := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("expected single root node, found %d", stats.RootCount))
		report.Errors = append(report.Errors, err.Error())
		multi.Add(err)
	}

	// Validate node-level constraints and edge predicates.
	for _, key := range g.NodeKeys() {
		n, _ := g.Node(key)
		if n.Timeout > 0 && n.EstimatedRun > n.Timeout {
			report.Warnings = append(report.Warnings, fmt.Sprintf("node %q estimated_run (%v) exceeds timeout (%v)", key, n.EstimatedRun, n.Timeout))
		}
		for _, e := range g.Outgoing(key) {
			if strings.TrimSpace(e.Condition) != "" {
				if _, err := ParsePredicate(e.Condition); err != nil {
					wrapped := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("invalid condition on edge %s->%s: %v", e.From, e.To, err))
					report.Errors = append(report.Errors, wrapped.Error())
					multi.Add(wrapped)
				}
			}
		}
	}

	// Detect cycles via deterministic 3-color DFS.
	if cycle := DetectCycle(g); len(cycle) > 0 {
		ce := &CycleError{Path: cycle}
		report.Errors = append(report.Errors, ce.Error())
		multi.Add(ce)
	} else if stats.NodeCount > 0 {
		plan, err := BuildPlan(g)
		if err == nil {
			if limits.MaxDepth > 0 && len(plan.Waves) > limits.MaxDepth {
				depthErr := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("dag depth %d exceeds limit %d", len(plan.Waves), limits.MaxDepth))
				report.Errors = append(report.Errors, depthErr.Error())
				multi.Add(depthErr)
			}
			if limits.MaxCriticalRun > 0 && plan.TotalDuration > limits.MaxCriticalRun {
				runErr := model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("critical path duration %v exceeds limit %v", plan.TotalDuration, limits.MaxCriticalRun))
				report.Errors = append(report.Errors, runErr.Error())
				multi.Add(runErr)
			}
		}
	}

	if err := multi.ErrOrNil(); err != nil {
		report.Valid = false
		return report, err
	}
	return report, nil
}

// DetectCycle performs a deterministic 3-color DFS and returns the cycle node sequence
// (closing back onto the start node) if any cycle exists, or nil if acyclic.
func DetectCycle(g *WorkflowDAG) []string {
	const (
		colorWhite = 0
		colorGray  = 1
		colorBlack = 2
	)

	color := make(map[string]int, len(g.nodes))
	stack := make([]string, 0, len(g.nodes))
	posInStack := make(map[string]int, len(g.nodes))

	var cycle []string
	var dfs func(u string) bool
	dfs = func(u string) bool {
		color[u] = colorGray
		posInStack[u] = len(stack)
		stack = append(stack, u)

		for _, e := range g.Outgoing(u) {
			v := e.To
			switch color[v] {
			case colorGray:
				start := posInStack[v]
				cycle = make([]string, 0, len(stack)-start+1)
				cycle = append(cycle, stack[start:]...)
				cycle = append(cycle, v)
				return true
			case colorWhite:
				if dfs(v) {
					return true
				}
			}
		}

		stack = stack[:len(stack)-1]
		delete(posInStack, u)
		color[u] = colorBlack
		return false
	}

	for _, key := range g.NodeKeys() {
		if color[key] == colorWhite {
			if dfs(key) {
				return cycle
			}
		}
	}
	return nil
}
""",
    'internal/gateway/gateway_test.go': r"""package gateway

import (
	"bytes"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
	"github.com/chronoflow/engine/internal/scheduler"
	"github.com/chronoflow/engine/internal/wal"
)

func newTestGateway(t *testing.T, apiToken string) (*Gateway, *scheduler.Orchestrator, *ratelimit.ManualClock) {
	t.Helper()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC))
	w, err := wal.Open(wal.Options{Dir: t.TempDir(), MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal.Open failed: %v", err)
	}
	t.Cleanup(func() { _ = w.Close() })

	orch := scheduler.NewOrchestrator(scheduler.DefaultOrchestratorConfig(), clk, nil, nil, w, nil, nil)
	_ = orch.RegisterTenant(model.TenantConfig{
		ID:   "acme",
		Name: "Acme",
		Tier: model.TierStandard,
		Quota: model.QuotaProfile{
			RatePerSec:  100,
			Burst:       100,
			MaxInFlight: 2,
		},
	})
	_ = orch.RegisterWorker(scheduler.WorkerInfo{ID: "w1", MaxConcurrency: 4})
	_ = orch.RegisterWorker(scheduler.WorkerInfo{ID: "w2", MaxConcurrency: 4})

	cfg := DefaultGatewayConfig()
	cfg.APIToken = apiToken
	gw := NewGateway(cfg, orch, clk)
	return gw, orch, clk
}

func doJSONRequest(t *testing.T, h http.Handler, method, path string, body any, headers map[string]string) *httptest.ResponseRecorder {
	t.Helper()
	var buf bytes.Buffer
	if body != nil {
		if err := json.NewEncoder(&buf).Encode(body); err != nil {
			t.Fatalf("encode body: %v", err)
		}
	}
	req := httptest.NewRequest(method, path, &buf)
	req.Header.Set("Content-Type", "application/json")
	for k, v := range headers {
		req.Header.Set(k, v)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	return rec
}

func TestGatewayAuthHealthAndMetrics(t *testing.T) {
	t.Parallel()
	gw, _, _ := newTestGateway(t, "secret-token")

	// Health endpoint bypasses bearer auth.
	hResp := doJSONRequest(t, gw, http.MethodGet, "/v1/health", nil, nil)
	if hResp.Code != http.StatusOK {
		t.Fatalf("GET /v1/health = %d, want 200", hResp.Code)
	}

	// Protected endpoint without auth -> 401.
	unauth := doJSONRequest(t, gw, http.MethodGet, "/v1/metrics", nil, nil)
	if unauth.Code != http.StatusUnauthorized {
		t.Fatalf("GET /v1/metrics without auth = %d, want 401", unauth.Code)
	}

	// Protected endpoint with valid token -> 200.
	authHeaders := map[string]string{"Authorization": "Bearer secret-token"}
	mResp := doJSONRequest(t, gw, http.MethodGet, "/v1/metrics", nil, authHeaders)
	if mResp.Code != http.StatusOK || !strings.Contains(mResp.Body.String(), "chronoflow_http_requests_total") {
		t.Fatalf("GET /v1/metrics = %d body=%q", mResp.Code, mResp.Body.String())
	}
}

func TestGatewayIdempotencyReplayAndConflict(t *testing.T) {
	t.Parallel()
	gw, _, _ := newTestGateway(t, "")

	headers := map[string]string{
		"X-Tenant-ID":     "acme",
		"Idempotency-Key": "idem-001",
	}
	payload := map[string]any{
		"id":       "job-idem",
		"priority": "high",
		"payload":  map[string]string{"op": "sync"},
	}

	first := doJSONRequest(t, gw, http.MethodPost, "/v1/jobs", payload, headers)
	if first.Code != http.StatusCreated {
		t.Fatalf("first submit = %d body=%s", first.Code, first.Body.String())
	}

	replay := doJSONRequest(t, gw, http.MethodPost, "/v1/jobs", payload, headers)
	if replay.Code != http.StatusCreated || replay.Header().Get("X-Idempotency-Replayed") != "true" {
		t.Fatalf("replay submit = %d header=%q", replay.Code, replay.Header().Get("X-Idempotency-Replayed"))
	}

	// Same idempotency key with mutated payload -> 409 Conflict.
	mutated := map[string]any{
		"id":       "job-idem",
		"priority": "high",
		"payload":  map[string]string{"op": "delete"},
	}
	conflict := doJSONRequest(t, gw, http.MethodPost, "/v1/jobs", mutated, headers)
	if conflict.Code != http.StatusConflict {
		t.Fatalf("mutated idempotency replay = %d, want 409", conflict.Code)
	}
}

func TestGatewayLeaseFencingAndErrorMapping(t *testing.T) {
	t.Parallel()
	gw, _, clk := newTestGateway(t, "")

	// Submit job-1 and job-2 (filling MaxInFlight=2).
	for _, id := range []string{"gw-j1", "gw-j2"} {
		resp := doJSONRequest(t, gw, http.MethodPost, "/v1/jobs", map[string]any{
			"id":        id,
			"tenant_id": "acme",
			"priority":  "normal",
		}, nil)
		if resp.Code != http.StatusCreated {
			t.Fatalf("submit %s = %d body=%s", id, resp.Code, resp.Body.String())
		}
	}

	// Third job exceeds MaxInFlight -> must map ErrQuotaExceeded to HTTP 429 Too Many Requests.
	quotaResp := doJSONRequest(t, gw, http.MethodPost, "/v1/jobs", map[string]any{
		"id":        "gw-j3",
		"tenant_id": "acme",
		"priority":  "normal",
	}, nil)
	if quotaResp.Code != http.StatusTooManyRequests {
		t.Fatalf("quota exceeded status = %d, want 429; body=%s", quotaResp.Code, quotaResp.Body.String())
	}

	// Dispatch gw-j1 to w1.
	dispResp := doJSONRequest(t, gw, http.MethodPost, "/v1/dispatch", map[string]any{
		"worker_id":    "w1",
		"lease_ttl_ms": 5000,
	}, nil)
	if dispResp.Code != http.StatusOK {
		t.Fatalf("dispatch = %d body=%s", dispResp.Code, dispResp.Body.String())
	}
	var disp dispatchResponse
	if err := json.Unmarshal(dispResp.Body.Bytes(), &disp); err != nil {
		t.Fatalf("unmarshal dispatch: %v", err)
	}
	if disp.Lease == nil || disp.Lease.FenceToken == 0 {
		t.Fatalf("expected non-zero lease fence token: %+v", disp.Lease)
	}

	// Valid heartbeat with current fence_token -> 200 OK.
	hbOK := doJSONRequest(t, gw, http.MethodPost, "/v1/leases/"+string(disp.Job.Spec.ID)+"/heartbeat", map[string]any{
		"worker_id":   "w1",
		"fence_token": disp.Lease.FenceToken,
		"ttl_ms":      5000,
	}, nil)
	if hbOK.Code != http.StatusOK {
		t.Fatalf("valid heartbeat = %d body=%s", hbOK.Code, hbOK.Body.String())
	}

	// Stale fence_token on complete -> 409 Conflict with code STALE_FENCE.
	staleResp := doJSONRequest(t, gw, http.MethodPost, "/v1/leases/"+string(disp.Job.Spec.ID)+"/complete", map[string]any{
		"worker_id":   "w1",
		"fence_token": disp.Lease.FenceToken + 99,
		"succeeded":   true,
	}, nil)
	if staleResp.Code != http.StatusConflict || !strings.Contains(staleResp.Body.String(), "STALE_FENCE") {
		t.Fatalf("stale complete = %d body=%s, want 409 STALE_FENCE", staleResp.Code, staleResp.Body.String())
	}

	// Advance past lease expiry -> complete must return 410 Gone with LEASE_EXPIRED.
	clk.Advance(6 * time.Second)
	expResp := doJSONRequest(t, gw, http.MethodPost, "/v1/leases/"+string(disp.Job.Spec.ID)+"/complete", map[string]any{
		"worker_id":   "w1",
		"fence_token": disp.Lease.FenceToken,
		"succeeded":   true,
	}, nil)
	if expResp.Code != http.StatusGone || !strings.Contains(expResp.Body.String(), "LEASE_EXPIRED") {
		t.Fatalf("expired complete = %d body=%s, want 410 LEASE_EXPIRED", expResp.Code, expResp.Body.String())
	}
}
""",
    'internal/gateway/idempotency.go': r"""package gateway

import (
	"fmt"
	"sort"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
)

// IdempotencyStatus tracks whether an idempotent request is currently executing or completed.
type IdempotencyStatus string

const (
	IdempotencyInFlight  IdempotencyStatus = "in_flight"
	IdempotencyCompleted IdempotencyStatus = "completed"
)

// IdempotencyRecord stores cached HTTP outcome metadata keyed by tenant + idempotency key.
type IdempotencyRecord struct {
	Key         string            `json:"key"`
	TenantID    model.TenantID    `json:"tenant_id"`
	Fingerprint string            `json:"fingerprint"`
	Status      IdempotencyStatus `json:"status"`
	StatusCode  int               `json:"status_code"`
	Body        []byte            `json:"body,omitempty"`
	CreatedAt   time.Time         `json:"created_at"`
	ExpiresAt   time.Time         `json:"expires_at"`
}

// Clone returns an independent copy of IdempotencyRecord.
func (r IdempotencyRecord) Clone() IdempotencyRecord {
	cp := r
	if r.Body != nil {
		cp.Body = make([]byte, len(r.Body))
		copy(cp.Body, r.Body)
	}
	return cp
}

// IdempotencyStore provides bounded TTL deduplication with payload-fingerprint conflict detection.
type IdempotencyStore struct {
	mu         sync.Mutex
	clock      ratelimit.Clock
	ttl        time.Duration
	maxEntries int
	records    map[string]IdempotencyRecord
}

// NewIdempotencyStore builds a bounded TTL IdempotencyStore.
func NewIdempotencyStore(ttl time.Duration, maxEntries int, clock ratelimit.Clock) *IdempotencyStore {
	if ttl <= 0 {
		ttl = 10 * time.Minute
	}
	if maxEntries <= 0 {
		maxEntries = 10000
	}
	if clock == nil {
		clock = ratelimit.RealClock{}
	}
	return &IdempotencyStore{
		clock:      clock,
		ttl:        ttl,
		maxEntries: maxEntries,
		records:    make(map[string]IdempotencyRecord),
	}
}

func makeIdemKey(tenantID model.TenantID, key string) string {
	return string(tenantID) + "\x00" + key
}

// Begin checks whether (tenantID, key) already exists:
// - If absent or expired: reserves an in-flight entry and returns (nil, nil).
// - If completed with matching fingerprint: returns (cachedRecord, nil).
// - If fingerprint differs or another request is currently in-flight: returns model.ErrConflict.
func (s *IdempotencyStore) Begin(tenantID model.TenantID, key, fingerprint string) (*IdempotencyRecord, error) {
	if tenantID == "" || key == "" {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "tenant_id and idempotency key are required")
	}

	s.mu.Lock()
	defer s.mu.Unlock()

	now := s.clock.Now()
	composite := makeIdemKey(tenantID, key)

	if existing, ok := s.records[composite]; ok {
		if now.Before(existing.ExpiresAt) {
			if existing.Fingerprint != fingerprint {
				return nil, model.WrapError(
					model.CodeConflict,
					model.ErrConflict,
					fmt.Sprintf("idempotency key %q reused with different request payload", key),
				)
			}
			if existing.Status == IdempotencyInFlight {
				return nil, model.WrapError(
					model.CodeConflict,
					model.ErrConflict,
					fmt.Sprintf("idempotency key %q is already in flight", key),
				)
			}
			cp := existing.Clone()
			return &cp, nil
		}
		delete(s.records, composite)
	}

	if len(s.records) >= s.maxEntries {
		s.evictLocked(now)
	}

	s.records[composite] = IdempotencyRecord{
		Key:         key,
		TenantID:    tenantID,
		Fingerprint: fingerprint,
		Status:      IdempotencyInFlight,
		CreatedAt:   now,
		ExpiresAt:   now.Add(s.ttl),
	}
	return nil, nil
}

// Complete stores the final HTTP status code and response body for an in-flight idempotency key.
func (s *IdempotencyStore) Complete(tenantID model.TenantID, key string, statusCode int, body []byte) {
	if tenantID == "" || key == "" {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()

	composite := makeIdemKey(tenantID, key)
	rec, ok := s.records[composite]
	if !ok {
		return
	}
	rec.Status = IdempotencyCompleted
	rec.StatusCode = statusCode
	rec.Body = append([]byte(nil), body...)
	rec.ExpiresAt = s.clock.Now().Add(s.ttl)
	s.records[composite] = rec
}

// Abort removes an in-flight idempotency reservation when the underlying request failed transiently.
func (s *IdempotencyStore) Abort(tenantID model.TenantID, key string) {
	if tenantID == "" || key == "" {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()

	composite := makeIdemKey(tenantID, key)
	if rec, ok := s.records[composite]; ok && rec.Status == IdempotencyInFlight {
		delete(s.records, composite)
	}
}

// Prune removes all expired entries and returns the count removed.
func (s *IdempotencyStore) Prune() int {
	s.mu.Lock()
	defer s.mu.Unlock()

	now := s.clock.Now()
	removed := 0
	for k, rec := range s.records {
		if !now.Before(rec.ExpiresAt) {
			delete(s.records, k)
			removed++
		}
	}
	return removed
}

func (s *IdempotencyStore) evictLocked(now time.Time) {
	for k, rec := range s.records {
		if !now.Before(rec.ExpiresAt) {
			delete(s.records, k)
		}
	}
	if len(s.records) < s.maxEntries {
		return
	}

	type kv struct {
		key       string
		createdAt time.Time
	}
	all := make([]kv, 0, len(s.records))
	for k, rec := range s.records {
		all = append(all, kv{key: k, createdAt: rec.CreatedAt})
	}
	sort.Slice(all, func(i, j int) bool {
		return all[i].createdAt.Before(all[j].createdAt)
	})
	dropCount := len(all)/10 + 1
	if dropCount > len(all) {
		dropCount = len(all)
	}
	for i := 0; i < dropCount; i++ {
		delete(s.records, all[i].key)
	}
}

// Len returns the number of entries currently cached in the store.
func (s *IdempotencyStore) Len() int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return len(s.records)
}
""",
    'internal/gateway/middleware.go': r"""package gateway

import (
	"context"
	"crypto/subtle"
	"encoding/json"
	"fmt"
	"net/http"
	"strings"
	"sync/atomic"
	"time"

	"github.com/chronoflow/engine/internal/metrics"
	"github.com/chronoflow/engine/internal/model"
)

type ctxKey int

const (
	ctxKeyRequestID ctxKey = iota + 1
	ctxKeyTenantID
)

// Middleware transforms an http.Handler into a wrapped http.Handler.
type Middleware func(http.Handler) http.Handler

// Chain composes middlewares left-to-right around the final handler.
func Chain(h http.Handler, mws ...Middleware) http.Handler {
	for i := len(mws) - 1; i >= 0; i-- {
		h = mws[i](h)
	}
	return h
}

// RequestIDFromContext returns the correlation request ID injected into ctx.
func RequestIDFromContext(ctx context.Context) string {
	v, _ := ctx.Value(ctxKeyRequestID).(string)
	return v
}

// TenantIDFromContext returns the tenant ID extracted from request headers.
func TenantIDFromContext(ctx context.Context) model.TenantID {
	v, _ := ctx.Value(ctxKeyTenantID).(model.TenantID)
	return v
}

type statusCaptureWriter struct {
	http.ResponseWriter
	statusCode int
	bytesOut   int
}

func (w *statusCaptureWriter) WriteHeader(code int) {
	w.statusCode = code
	w.ResponseWriter.WriteHeader(code)
}

func (w *statusCaptureWriter) Write(p []byte) (int, error) {
	if w.statusCode == 0 {
		w.statusCode = http.StatusOK
	}
	n, err := w.ResponseWriter.Write(p)
	w.bytesOut += n
	return n, err
}

// RequestIDMiddleware attaches or preserves X-Request-ID on every request/response.
func RequestIDMiddleware() Middleware {
	var seq atomic.Uint64
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			reqID := strings.TrimSpace(r.Header.Get("X-Request-ID"))
			if reqID == "" {
				reqID = fmt.Sprintf("req-%d", seq.Add(1))
			}
			w.Header().Set("X-Request-ID", reqID)
			ctx := context.WithValue(r.Context(), ctxKeyRequestID, reqID)
			next.ServeHTTP(w, r.WithContext(ctx))
		})
	}
}

// TenantHeaderMiddleware extracts X-Tenant-ID into request context when present.
func TenantHeaderMiddleware() Middleware {
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			tid := strings.TrimSpace(r.Header.Get("X-Tenant-ID"))
			if tid != "" {
				ctx := context.WithValue(r.Context(), ctxKeyTenantID, model.TenantID(tid))
				r = r.WithContext(ctx)
			}
			next.ServeHTTP(w, r)
		})
	}
}

// MaxBodyBytesMiddleware bounds incoming HTTP request bodies to protect gateway memory.
func MaxBodyBytesMiddleware(limit int64) Middleware {
	if limit <= 0 {
		limit = 1 << 20 // 1 MiB
	}
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Body != nil {
				r.Body = http.MaxBytesReader(w, r.Body, limit)
			}
			next.ServeHTTP(w, r)
		})
	}
}

// AuthTokenMiddleware enforces constant-time bearer token validation when apiToken is non-empty.
// Health endpoints remain unauthenticated for infrastructure probes.
func AuthTokenMiddleware(apiToken string) Middleware {
	expected := []byte(apiToken)
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if len(expected) == 0 || r.URL.Path == "/v1/health" {
				next.ServeHTTP(w, r)
				return
			}
			authHeader := r.Header.Get("Authorization")
			if !strings.HasPrefix(authHeader, "Bearer ") {
				writeJSONError(w, http.StatusUnauthorized, "UNAUTHORIZED", "missing bearer token")
				return
			}
			provided := []byte(strings.TrimPrefix(authHeader, "Bearer "))
			if subtle.ConstantTimeCompare(provided, expected) != 1 {
				writeJSONError(w, http.StatusUnauthorized, "UNAUTHORIZED", "invalid bearer token")
				return
			}
			next.ServeHTTP(w, r)
		})
	}
}

// RecoveryMiddleware converts handler panics into safe structured HTTP 500 responses.
func RecoveryMiddleware(reg *metrics.Registry) Middleware {
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			defer func() {
				if rec := recover(); rec != nil {
					if reg != nil {
						reg.IncCounter("chronoflow_http_panics_total", metrics.Labels{"path": r.URL.Path})
					}
					writeJSONError(w, http.StatusInternalServerError, string(model.CodeInternal), "internal server error")
				}
			}()
			next.ServeHTTP(w, r)
		})
	}
}

// MetricsMiddleware records request counts and latency histograms per method/status.
func MetricsMiddleware(reg *metrics.Registry) Middleware {
	return func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if reg == nil {
				next.ServeHTTP(w, r)
				return
			}
			start := time.Now()
			capWriter := &statusCaptureWriter{ResponseWriter: w, statusCode: http.StatusOK}
			next.ServeHTTP(capWriter, r)
			elapsedMs := float64(time.Since(start).Microseconds()) / 1000.0
			labels := metrics.Labels{
				"method": r.Method,
				"status": fmt.Sprintf("%d", capWriter.statusCode),
			}
			reg.IncCounter("chronoflow_http_requests_total", labels)
			reg.ObserveHistogram("chronoflow_http_latency_ms", metrics.Labels{"method": r.Method}, elapsedMs)
		})
	}
}

func writeJSONError(w http.ResponseWriter, status int, code, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{
		"code":  code,
		"error": message,
	})
}
""",
    'internal/gateway/server.go': r"""package gateway

import (
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strings"
	"time"

	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
	"github.com/chronoflow/engine/internal/scheduler"
)

// GatewayConfig configures HTTP gateway limits, auth token, and idempotency retention.
type GatewayConfig struct {
	APIToken        string
	MaxBodyBytes    int64
	IdempotencyTTL  time.Duration
	MaxIdemEntries  int
	DefaultLeaseTTL time.Duration
}

// DefaultGatewayConfig returns sensible production gateway defaults.
func DefaultGatewayConfig() GatewayConfig {
	return GatewayConfig{
		MaxBodyBytes:    1 << 20,
		IdempotencyTTL:  10 * time.Minute,
		MaxIdemEntries:  10000,
		DefaultLeaseTTL: 30 * time.Second,
	}
}

// Gateway exposes HTTP/JSON REST endpoints backed by a scheduler.Orchestrator.
type Gateway struct {
	cfg     GatewayConfig
	orch    *scheduler.Orchestrator
	idem    *IdempotencyStore
	handler http.Handler
}

// NewGateway constructs a fully wired HTTP Gateway handler.
func NewGateway(cfg GatewayConfig, orch *scheduler.Orchestrator, clock ratelimit.Clock) *Gateway {
	if cfg.MaxBodyBytes <= 0 {
		cfg.MaxBodyBytes = DefaultGatewayConfig().MaxBodyBytes
	}
	if cfg.DefaultLeaseTTL <= 0 {
		cfg.DefaultLeaseTTL = DefaultGatewayConfig().DefaultLeaseTTL
	}
	gw := &Gateway{
		cfg:  cfg,
		orch: orch,
		idem: NewIdempotencyStore(cfg.IdempotencyTTL, cfg.MaxIdemEntries, clock),
	}

	mux := http.NewServeMux()
	mux.HandleFunc("POST /v1/jobs", gw.handleSubmitJob)
	mux.HandleFunc("GET /v1/jobs/{id}", gw.handleGetJob)
	mux.HandleFunc("POST /v1/jobs/{id}/cancel", gw.handleCancelJob)
	mux.HandleFunc("POST /v1/workers", gw.handleRegisterWorker)
	mux.HandleFunc("POST /v1/dispatch", gw.handleDispatchNext)
	mux.HandleFunc("POST /v1/leases/{id}/heartbeat", gw.handleRenewLease)
	mux.HandleFunc("POST /v1/leases/{id}/complete", gw.handleCompleteLease)
	mux.HandleFunc("GET /v1/tenants/{id}/quota", gw.handleGetTenantQuota)
	mux.HandleFunc("GET /v1/health", gw.handleHealth)
	mux.HandleFunc("GET /v1/metrics", gw.handleMetrics)

	gw.handler = Chain(
		mux,
		RecoveryMiddleware(orch.Metrics()),
		RequestIDMiddleware(),
		TenantHeaderMiddleware(),
		MaxBodyBytesMiddleware(cfg.MaxBodyBytes),
		AuthTokenMiddleware(cfg.APIToken),
		MetricsMiddleware(orch.Metrics()),
	)
	return gw
}

// ServeHTTP delegates HTTP requests through the configured middleware chain and router.
func (g *Gateway) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	g.handler.ServeHTTP(w, r)
}

type submitJobPayload struct {
	ID             model.JobID       `json:"id"`
	TenantID       model.TenantID    `json:"tenant_id"`
	WorkflowID     model.WorkflowID  `json:"workflow_id,omitempty"`
	NodeKey        string            `json:"node_key,omitempty"`
	Priority       string            `json:"priority,omitempty"`
	Payload        map[string]string `json:"payload,omitempty"`
	Labels         map[string]string `json:"labels,omitempty"`
	CostUnits      int               `json:"cost_units,omitempty"`
	TimeoutMs      int64             `json:"timeout_ms,omitempty"`
	MaxAttempts    int               `json:"max_attempts,omitempty"`
	IdempotencyKey string            `json:"idempotency_key,omitempty"`
}

func (g *Gateway) handleSubmitJob(w http.ResponseWriter, r *http.Request) {
	var body submitJobPayload
	if err := decodeJSONBody(r, &body); err != nil {
		writeEngineError(w, err)
		return
	}

	if body.TenantID == "" {
		body.TenantID = TenantIDFromContext(r.Context())
	}
	prio, err := model.ParsePriority(body.Priority)
	if err != nil {
		writeEngineError(w, err)
		return
	}

	idemKey := strings.TrimSpace(r.Header.Get("Idempotency-Key"))
	if idemKey == "" {
		idemKey = strings.TrimSpace(body.IdempotencyKey)
	}

	retryPolicy := model.DefaultRetryPolicy()
	if body.MaxAttempts > 0 {
		retryPolicy.MaxAttempts = body.MaxAttempts
	}

	spec := model.JobSpec{
		ID:             body.ID,
		TenantID:       body.TenantID,
		WorkflowID:     body.WorkflowID,
		NodeKey:        body.NodeKey,
		Priority:       prio,
		Payload:        body.Payload,
		Labels:         body.Labels,
		CostUnits:      body.CostUnits,
		Timeout:        time.Duration(body.TimeoutMs) * time.Millisecond,
		RetryPolicy:    retryPolicy,
		IdempotencyKey: idemKey,
	}
	spec.Normalize()

	if idemKey != "" {
		fp := model.JobFingerprint(spec)
		cached, err := g.idem.Begin(spec.TenantID, idemKey, fp)
		if err != nil {
			writeEngineError(w, err)
			return
		}
		if cached != nil {
			w.Header().Set("Content-Type", "application/json")
			w.Header().Set("X-Idempotency-Replayed", "true")
			w.WriteHeader(cached.StatusCode)
			_, _ = w.Write(cached.Body)
			return
		}
	}

	rec, err := g.orch.SubmitJob(r.Context(), spec)
	if err != nil {
		if idemKey != "" {
			g.idem.Abort(spec.TenantID, idemKey)
		}
		writeEngineError(w, err)
		return
	}

	raw, err := json.Marshal(rec)
	if err != nil {
		if idemKey != "" {
			g.idem.Abort(spec.TenantID, idemKey)
		}
		writeJSONError(w, http.StatusInternalServerError, string(model.CodeInternal), "failed to encode job response")
		return
	}
	if idemKey != "" {
		g.idem.Complete(spec.TenantID, idemKey, http.StatusCreated, raw)
	}
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(http.StatusCreated)
	_, _ = w.Write(raw)
}

func (g *Gateway) handleGetJob(w http.ResponseWriter, r *http.Request) {
	jobID := model.JobID(r.PathValue("id"))
	rec, err := g.orch.GetJob(jobID)
	if err != nil {
		writeEngineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, rec)
}

type cancelJobPayload struct {
	Reason string `json:"reason"`
}

func (g *Gateway) handleCancelJob(w http.ResponseWriter, r *http.Request) {
	jobID := model.JobID(r.PathValue("id"))
	var payload cancelJobPayload
	if r.Body != nil {
		_ = decodeJSONBody(r, &payload)
	}
	rec, err := g.orch.CancelJob(r.Context(), jobID, payload.Reason)
	if err != nil {
		writeEngineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, rec)
}

type registerWorkerPayload struct {
	ID             string            `json:"id"`
	Zone           string            `json:"zone,omitempty"`
	MaxConcurrency int               `json:"max_concurrency"`
	Labels         map[string]string `json:"labels,omitempty"`
}

func (g *Gateway) handleRegisterWorker(w http.ResponseWriter, r *http.Request) {
	var payload registerWorkerPayload
	if err := decodeJSONBody(r, &payload); err != nil {
		writeEngineError(w, err)
		return
	}
	err := g.orch.RegisterWorker(scheduler.WorkerInfo{
		ID:             payload.ID,
		Zone:           payload.Zone,
		MaxConcurrency: payload.MaxConcurrency,
		Labels:         payload.Labels,
	})
	if err != nil {
		writeEngineError(w, err)
		return
	}
	info, _ := g.orch.Workers().Get(payload.ID)
	writeJSON(w, http.StatusCreated, info)
}

type dispatchPayload struct {
	WorkerID   string `json:"worker_id"`
	LeaseTTLMs int64  `json:"lease_ttl_ms,omitempty"`
}

type dispatchResponse struct {
	Job   *model.JobRecord `json:"job"`
	Lease *model.LeaseInfo `json:"lease"`
}

func (g *Gateway) handleDispatchNext(w http.ResponseWriter, r *http.Request) {
	var payload dispatchPayload
	if err := decodeJSONBody(r, &payload); err != nil {
		writeEngineError(w, err)
		return
	}
	ttl := g.cfg.DefaultLeaseTTL
	if payload.LeaseTTLMs > 0 {
		ttl = time.Duration(payload.LeaseTTLMs) * time.Millisecond
	}
	job, lease, err := g.orch.DispatchNext(r.Context(), payload.WorkerID, ttl)
	if err != nil {
		writeEngineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, dispatchResponse{Job: job, Lease: lease})
}

type renewLeasePayload struct {
	WorkerID   string `json:"worker_id"`
	FenceToken uint64 `json:"fence_token"`
	TTLMs      int64  `json:"ttl_ms"`
}

func (g *Gateway) handleRenewLease(w http.ResponseWriter, r *http.Request) {
	jobID := model.JobID(r.PathValue("id"))
	var payload renewLeasePayload
	if err := decodeJSONBody(r, &payload); err != nil {
		writeEngineError(w, err)
		return
	}
	ttl := g.cfg.DefaultLeaseTTL
	if payload.TTLMs > 0 {
		ttl = time.Duration(payload.TTLMs) * time.Millisecond
	}

	lease, err := g.orch.RenewLease(r.Context(), model.RenewLeaseRequest{
		JobID:      jobID,
		WorkerID:   payload.WorkerID,
		FenceToken: 0,
		TTL:        ttl,
	})
	if err != nil {
		writeEngineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, lease)
}

type completeLeasePayload struct {
	WorkerID   string            `json:"worker_id"`
	FenceToken uint64            `json:"fence_token"`
	Succeeded  bool              `json:"succeeded"`
	Output     map[string]string `json:"output,omitempty"`
	ErrorMsg   string            `json:"error,omitempty"`
}

func (g *Gateway) handleCompleteLease(w http.ResponseWriter, r *http.Request) {
	jobID := model.JobID(r.PathValue("id"))
	var payload completeLeasePayload
	if err := decodeJSONBody(r, &payload); err != nil {
		writeEngineError(w, err)
		return
	}

	rec, err := g.orch.CompleteJob(r.Context(), model.CompletionRequest{
		JobID:      jobID,
		WorkerID:   payload.WorkerID,
		FenceToken: 0,
		Succeeded:  payload.Succeeded,
		Output:     payload.Output,
		ErrorMsg:   payload.ErrorMsg,
	})
	if err != nil {
		writeEngineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, rec)
}

func (g *Gateway) handleGetTenantQuota(w http.ResponseWriter, r *http.Request) {
	tenantID := model.TenantID(r.PathValue("id"))
	snap, err := g.orch.Quota().Snapshot(tenantID)
	if err != nil {
		writeEngineError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, snap)
}

func (g *Gateway) handleHealth(w http.ResponseWriter, r *http.Request) {
	report := g.orch.Health().CheckAll(r.Context())
	status := http.StatusOK
	if !report.Ready {
		status = http.StatusServiceUnavailable
	}
	writeJSON(w, status, report)
}

func (g *Gateway) handleMetrics(w http.ResponseWriter, _ *http.Request) {
	w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
	w.WriteHeader(http.StatusOK)
	_, _ = io.WriteString(w, g.orch.Metrics().ExportPrometheus())
}

func decodeJSONBody(r *http.Request, dst any) error {
	if r.Body == nil {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "request body is required")
	}
	dec := json.NewDecoder(r.Body)
	if err := dec.Decode(dst); err != nil {
		if errors.Is(err, io.EOF) {
			return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "empty json body")
		}
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "malformed json body")
	}
	return nil
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func writeEngineError(w http.ResponseWriter, err error) {
	code := model.CodeOf(err)
	status := http.StatusInternalServerError

	switch {
	case errors.Is(err, model.ErrInvalidInput):
		status = http.StatusBadRequest
	case errors.Is(err, model.ErrNotFound):
		status = http.StatusNotFound
	case errors.Is(err, model.ErrConflict):
		status = http.StatusConflict
	case errors.Is(err, model.ErrQuotaExceeded):
		status = http.StatusServiceUnavailable
	case errors.Is(err, model.ErrQueueFull), errors.Is(err, model.ErrWorkerDraining):
		status = http.StatusServiceUnavailable
	case errors.Is(err, model.ErrTenantDisabled):
		status = http.StatusForbidden
	}

	writeJSONError(w, status, string(code), err.Error())
}
""",
    'internal/health/circuit_breaker.go': r"""package health

import (
	"fmt"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
)

// BreakerState represents the operational state of a CircuitBreaker.
type BreakerState string

const (
	StateClosed   BreakerState = "closed"
	StateOpen     BreakerState = "open"
	StateHalfOpen BreakerState = "half_open"
)

// BreakerConfig configures failure ratios, cooldown durations, and half-open probe caps.
type BreakerConfig struct {
	Name              string
	WindowSize        int
	MinSamples        int
	FailureRatio      float64
	BaseCooldown      time.Duration
	MaxCooldown       time.Duration
	HalfOpenMaxProbes int
	HalfOpenSuccesses int
	OnStateChange     func(name string, from, to BreakerState)
}

// DefaultBreakerConfig returns conservative production circuit-breaker thresholds.
func DefaultBreakerConfig(name string) BreakerConfig {
	return BreakerConfig{
		Name:              name,
		WindowSize:        20,
		MinSamples:        5,
		FailureRatio:      0.5,
		BaseCooldown:      5 * time.Second,
		MaxCooldown:       60 * time.Second,
		HalfOpenMaxProbes: 2,
		HalfOpenSuccesses: 2,
	}
}

// BreakerMetrics summarizes current circuit breaker telemetry.
type BreakerMetrics struct {
	Name              string        `json:"name"`
	State             BreakerState  `json:"state"`
	WindowSamples     int           `json:"window_samples"`
	WindowFailures    int           `json:"window_failures"`
	FailureRatio      float64       `json:"failure_ratio"`
	ConsecutiveOpens  int           `json:"consecutive_opens"`
	CooldownRemaining time.Duration `json:"cooldown_remaining"`
	TotalAllowed      uint64        `json:"total_allowed"`
	TotalRejected     uint64        `json:"total_rejected"`
}

// CircuitBreaker protects downstream subsystems with a sliding outcome window and half-open probing.
type CircuitBreaker struct {
	mu                sync.Mutex
	cfg               BreakerConfig
	clock             ratelimit.Clock
	state             BreakerState
	outcomes          []bool // true=success, false=failure
	cursor            int
	filled            int
	openedAt          time.Time
	consecutiveOpens  int
	halfOpenInFlight  int
	halfOpenSuccesses int
	totalAllowed      uint64
	totalRejected     uint64
}

// NewCircuitBreaker constructs a CircuitBreaker using cfg and clock.
func NewCircuitBreaker(cfg BreakerConfig, clock ratelimit.Clock) (*CircuitBreaker, error) {
	if cfg.WindowSize < 1 {
		cfg.WindowSize = 20
	}
	if cfg.MinSamples < 1 || cfg.MinSamples > cfg.WindowSize {
		cfg.MinSamples = minInt(5, cfg.WindowSize)
	}
	if cfg.FailureRatio <= 0 || cfg.FailureRatio > 1.0 {
		return nil, fmt.Errorf("failure ratio must be in (0, 1]")
	}
	if cfg.BaseCooldown <= 0 {
		cfg.BaseCooldown = 5 * time.Second
	}
	if cfg.MaxCooldown < cfg.BaseCooldown {
		cfg.MaxCooldown = cfg.BaseCooldown
	}
	if cfg.HalfOpenMaxProbes < 1 {
		cfg.HalfOpenMaxProbes = 1
	}
	if cfg.HalfOpenSuccesses < 1 {
		cfg.HalfOpenSuccesses = 1
	}
	if clock == nil {
		clock = ratelimit.RealClock{}
	}
	return &CircuitBreaker{
		cfg:      cfg,
		clock:    clock,
		state:    StateClosed,
		outcomes: make([]bool, cfg.WindowSize),
	}, nil
}

func minInt(a, b int) int {
	if a < b {
		return a
	}
	return b
}

func (cb *CircuitBreaker) currentCooldownLocked() time.Duration {
	if cb.consecutiveOpens <= 1 {
		return cb.cfg.BaseCooldown
	}
	d := cb.cfg.BaseCooldown
	for i := 1; i < cb.consecutiveOpens; i++ {
		d *= 2
		if d >= cb.cfg.MaxCooldown {
			return cb.cfg.MaxCooldown
		}
	}
	return d
}

func (cb *CircuitBreaker) transitionLocked(next BreakerState) func() {
	if cb.state == next {
		return nil
	}
	prev := cb.state
	cb.state = next
	if cb.cfg.OnStateChange == nil {
		return nil
	}
	fn := cb.cfg.OnStateChange
	name := cb.cfg.Name
	return func() {
		fn(name, prev, next)
	}
}

func (cb *CircuitBreaker) resetWindowLocked() {
	cb.cursor = 0
	cb.filled = 0
	for i := range cb.outcomes {
		cb.outcomes[i] = false
	}
}

func (cb *CircuitBreaker) windowStatsLocked() (samples, failures int, ratio float64) {
	samples = cb.filled
	for i := 0; i < cb.filled; i++ {
		if !cb.outcomes[i] {
			failures++
		}
	}
	if samples > 0 {
		ratio = float64(failures) / float64(samples)
	}
	return samples, failures, ratio
}

// Allow checks whether a new request is permitted through the circuit breaker.
func (cb *CircuitBreaker) Allow() error {
	cb.mu.Lock()
	var notify func()
	now := cb.clock.Now()

	switch cb.state {
	case StateClosed:
		cb.totalAllowed++
		cb.mu.Unlock()
		return nil

	case StateOpen:
		cooldown := cb.currentCooldownLocked()
		if now.Sub(cb.openedAt) < cooldown {
			cb.totalRejected++
			cb.mu.Unlock()
			return model.WrapError(model.CodeCircuitOpen, model.ErrCircuitOpen, fmt.Sprintf("circuit breaker %q is open", cb.cfg.Name))
		}
		notify = cb.transitionLocked(StateHalfOpen)
		cb.halfOpenInFlight = 1
		cb.halfOpenSuccesses = 0
		cb.totalAllowed++
		cb.mu.Unlock()
		if notify != nil {
			notify()
		}
		return nil

	case StateHalfOpen:
		if cb.halfOpenInFlight >= cb.cfg.HalfOpenMaxProbes {
			cb.totalRejected++
			cb.mu.Unlock()
			return model.WrapError(model.CodeCircuitOpen, model.ErrCircuitOpen, fmt.Sprintf("circuit breaker %q half-open probe limit reached", cb.cfg.Name))
		}
		cb.halfOpenInFlight++
		cb.totalAllowed++
		cb.mu.Unlock()
		return nil
	}

	cb.mu.Unlock()
	return nil
}

// RecordSuccess reports a successful execution outcome to the circuit breaker.
func (cb *CircuitBreaker) RecordSuccess() {
	cb.mu.Lock()
	var notify func()

	switch cb.state {
	case StateClosed:
		cb.recordWindowLocked(true)
	case StateHalfOpen:
		if cb.halfOpenInFlight > 0 {
			cb.halfOpenInFlight--
		}
		cb.halfOpenSuccesses++
		if cb.halfOpenSuccesses >= cb.cfg.HalfOpenSuccesses {
			cb.consecutiveOpens = 0
			cb.resetWindowLocked()
			notify = cb.transitionLocked(StateClosed)
		}
	}

	cb.mu.Unlock()
	if notify != nil {
		notify()
	}
}

// RecordFailure reports a failed execution outcome and opens the breaker if thresholds are tripped.
func (cb *CircuitBreaker) RecordFailure() {
	cb.mu.Lock()
	var notify func()
	now := cb.clock.Now()

	switch cb.state {
	case StateClosed:
		cb.recordWindowLocked(false)
		samples, _, ratio := cb.windowStatsLocked()
		if samples >= cb.cfg.MinSamples && ratio >= cb.cfg.FailureRatio {
			cb.openedAt = now
			cb.consecutiveOpens++
			notify = cb.transitionLocked(StateOpen)
		}
	case StateHalfOpen:
		if cb.halfOpenInFlight > 0 {
			cb.halfOpenInFlight--
		}
		cb.openedAt = now
		cb.consecutiveOpens++
		cb.halfOpenSuccesses = 0
		notify = cb.transitionLocked(StateOpen)
	}

	cb.mu.Unlock()
	if notify != nil {
		notify()
	}
}

func (cb *CircuitBreaker) recordWindowLocked(ok bool) {
	cb.outcomes[cb.cursor] = ok
	cb.cursor = (cb.cursor + 1) % len(cb.outcomes)
	if cb.filled < len(cb.outcomes) {
		cb.filled++
	}
}

// Execute runs fn guarded by the circuit breaker, recording success or failure automatically.
func (cb *CircuitBreaker) Execute(fn func() error) error {
	if err := cb.Allow(); err != nil {
		return err
	}
	err := fn()
	if err != nil {
		cb.RecordFailure()
		return err
	}
	cb.RecordSuccess()
	return nil
}

// State returns the current BreakerState (without mutating Open->HalfOpen).
func (cb *CircuitBreaker) State() BreakerState {
	cb.mu.Lock()
	defer cb.mu.Unlock()
	return cb.state
}

// Metrics returns a point-in-time telemetry snapshot of the circuit breaker.
func (cb *CircuitBreaker) Metrics() BreakerMetrics {
	cb.mu.Lock()
	defer cb.mu.Unlock()
	samples, failures, ratio := cb.windowStatsLocked()
	var rem time.Duration
	if cb.state == StateOpen {
		cd := cb.currentCooldownLocked()
		elapsed := cb.clock.Now().Sub(cb.openedAt)
		if elapsed < cd {
			rem = cd - elapsed
		}
	}
	return BreakerMetrics{
		Name:              cb.cfg.Name,
		State:             cb.state,
		WindowSamples:     samples,
		WindowFailures:    failures,
		FailureRatio:      ratio,
		ConsecutiveOpens:  cb.consecutiveOpens,
		CooldownRemaining: rem,
		TotalAllowed:      cb.totalAllowed,
		TotalRejected:     cb.totalRejected,
	}
}
""",
    'internal/health/health_test.go': r"""package health

import (
	"context"
	"errors"
	"sync/atomic"
	"testing"
	"time"

	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
)

func TestCircuitBreakerTransitionsAndHalfOpenCap(t *testing.T) {
	t.Parallel()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 0, 0, 0, 0, time.UTC))
	var transitions []BreakerState

	cfg := BreakerConfig{
		Name:              "wal-writer",
		WindowSize:        6,
		MinSamples:        4,
		FailureRatio:      0.5,
		BaseCooldown:      5 * time.Second,
		MaxCooldown:       20 * time.Second,
		HalfOpenMaxProbes: 1,
		HalfOpenSuccesses: 2,
		OnStateChange: func(_ string, _, to BreakerState) {
			transitions = append(transitions, to)
		},
	}
	cb, err := NewCircuitBreaker(cfg, clk)
	if err != nil {
		t.Fatalf("NewCircuitBreaker failed: %v", err)
	}

	// 2 successes + 2 failures -> 50% ratio with 4 samples -> opens.
	cb.RecordSuccess()
	cb.RecordSuccess()
	cb.RecordFailure()
	cb.RecordFailure()

	if cb.State() != StateOpen {
		t.Fatalf("State = %s, want open", cb.State())
	}
	if err := cb.Allow(); !errors.Is(err, model.ErrCircuitOpen) {
		t.Fatalf("expected ErrCircuitOpen during cooldown, got %v", err)
	}

	// Advance past cooldown -> half-open permits 1 probe, blocks 2nd concurrent probe.
	clk.Advance(6 * time.Second)
	if err := cb.Allow(); err != nil {
		t.Fatalf("first half-open probe should succeed, got %v", err)
	}
	if err := cb.Allow(); !errors.Is(err, model.ErrCircuitOpen) {
		t.Fatalf("second concurrent half-open probe should be blocked, got %v", err)
	}

	// 2 sequential half-open successes close the breaker.
	cb.RecordSuccess()
	if err := cb.Allow(); err != nil {
		t.Fatalf("second sequential half-open probe failed: %v", err)
	}
	cb.RecordSuccess()
	if cb.State() != StateClosed {
		t.Fatalf("State after recovery = %s, want closed", cb.State())
	}
	if len(transitions) != 3 || transitions[0] != StateOpen || transitions[1] != StateHalfOpen || transitions[2] != StateClosed {
		t.Fatalf("unexpected state transitions: %v", transitions)
	}
}

func TestCircuitBreakerExponentialCooldown(t *testing.T) {
	t.Parallel()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 0, 0, 0, 0, time.UTC))
	cb, err := NewCircuitBreaker(BreakerConfig{
		Name:              "db",
		WindowSize:        4,
		MinSamples:        2,
		FailureRatio:      0.5,
		BaseCooldown:      2 * time.Second,
		MaxCooldown:       10 * time.Second,
		HalfOpenMaxProbes: 1,
		HalfOpenSuccesses: 1,
	}, clk)
	if err != nil {
		t.Fatalf("NewCircuitBreaker failed: %v", err)
	}

	cb.RecordFailure()
	cb.RecordFailure()
	clk.Advance(2 * time.Second)
	if err := cb.Allow(); err != nil {
		t.Fatalf("half-open probe failed: %v", err)
	}
	// Fail half-open probe -> second open doubles cooldown to 4s.
	cb.RecordFailure()
	clk.Advance(3 * time.Second)
	if err := cb.Allow(); !errors.Is(err, model.ErrCircuitOpen) {
		t.Fatalf("expected breaker still open at 3s of 4s cooldown, got %v", err)
	}
	clk.Advance(1 * time.Second)
	if err := cb.Allow(); err != nil {
		t.Fatalf("expected breaker half-open at 4s, got %v", err)
	}
}

func TestMonitorFlapDampingAndCriticalWeighting(t *testing.T) {
	t.Parallel()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC))
	mon := NewMonitor(clk)

	var walFailing atomic.Bool
	var metricsFailing atomic.Bool

	_ = mon.Register(ProbeRegistration{
		Name:              "wal",
		Critical:          true,
		Timeout:           500 * time.Millisecond,
		FailureThreshold:  2,
		RecoveryThreshold: 2,
		Check: func(_ context.Context) error {
			if walFailing.Load() {
				return errors.New("disk full")
			}
			return nil
		},
	})
	_ = mon.Register(ProbeRegistration{
		Name:              "metrics",
		Critical:          false,
		Timeout:           500 * time.Millisecond,
		FailureThreshold:  1,
		RecoveryThreshold: 1,
		Check: func(_ context.Context) error {
			if metricsFailing.Load() {
				return errors.New("exporter slow")
			}
			return nil
		},
	})

	h := mon.CheckAll(context.Background())
	if h.Status != StatusHealthy || !h.Ready {
		t.Fatalf("expected healthy initially, got %+v", h)
	}

	// Non-critical failure degrades system but keeps Ready=true.
	metricsFailing.Store(true)
	h = mon.CheckAll(context.Background())
	if h.Status != StatusDegraded || !h.Ready {
		t.Fatalf("expected degraded+ready on non-critical failure, got %+v", h)
	}

	// Single critical failure (threshold=2) stays degraded; second triggers unhealthy + Ready=false.
	metricsFailing.Store(false)
	walFailing.Store(true)
	h = mon.CheckAll(context.Background())
	if h.Status != StatusDegraded || !h.Ready {
		t.Fatalf("expected degraded on 1/2 critical failures, got %+v", h)
	}
	h = mon.CheckAll(context.Background())
	if h.Status != StatusUnhealthy || h.Ready {
		t.Fatalf("expected unhealthy+not-ready on 2/2 critical failures, got %+v", h)
	}

	// Recovery requires 2 consecutive successes.
	walFailing.Store(false)
	h = mon.CheckAll(context.Background())
	if h.Status != StatusUnhealthy {
		t.Fatalf("expected flap damping to keep unhealthy after 1/2 recoveries, got %+v", h)
	}
	h = mon.CheckAll(context.Background())
	if h.Status != StatusHealthy || !h.Ready {
		t.Fatalf("expected healthy after 2/2 recoveries, got %+v", h)
	}
}

func TestWatchdogAlertDeduplication(t *testing.T) {
	t.Parallel()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 11, 0, 0, 0, time.UTC))
	mon := NewMonitor(clk)

	var broken atomic.Bool
	_ = mon.Register(ProbeRegistration{
		Name:              "storage",
		Critical:          true,
		Timeout:           200 * time.Millisecond,
		FailureThreshold:  1,
		RecoveryThreshold: 1,
		Check: func(_ context.Context) error {
			if broken.Load() {
				return errors.New("io error")
			}
			return nil
		},
	})

	var callbackCount atomic.Int32
	wd := NewWatchdog(mon, 10*time.Millisecond, 10, func(_ HealthAlert) {
		callbackCount.Add(1)
	})

	ctx := context.Background()
	wd.RunOnce(ctx) // healthy -> no alert
	broken.Store(true)
	wd.RunOnce(ctx) // healthy -> unhealthy (alert #1)
	wd.RunOnce(ctx) // still unhealthy -> deduplicated
	broken.Store(false)
	wd.RunOnce(ctx) // unhealthy -> healthy (alert #2)

	alerts := wd.Alerts()
	if len(alerts) != 2 || callbackCount.Load() != 2 {
		t.Fatalf("expected 2 deduplicated alerts, got len=%d callbacks=%d", len(alerts), callbackCount.Load())
	}
	if alerts[0].NextStatus != StatusUnhealthy || alerts[1].NextStatus != StatusHealthy {
		t.Fatalf("unexpected alert transitions: %+v", alerts)
	}
}
""",
    'internal/health/monitor.go': r"""package health

import (
	"context"
	"fmt"
	"sort"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/ratelimit"
)

// Status grades subsystem and aggregate cluster health.
type Status string

const (
	StatusHealthy   Status = "healthy"
	StatusDegraded  Status = "degraded"
	StatusUnhealthy Status = "unhealthy"
)

// ProbeFunc evaluates the live health of a single subsystem.
type ProbeFunc func(ctx context.Context) error

// ProbeRegistration configures timeout budgets and flap-damping thresholds for a subsystem probe.
type ProbeRegistration struct {
	Name              string
	Critical          bool
	Timeout           time.Duration
	FailureThreshold  int
	RecoveryThreshold int
	Check             ProbeFunc
}

// ComponentReport captures the evaluated status and probe telemetry of a registered component.
type ComponentReport struct {
	Name                 string        `json:"name"`
	Critical             bool          `json:"critical"`
	Status               Status        `json:"status"`
	ConsecutiveFailures  int           `json:"consecutive_failures"`
	ConsecutiveSuccesses int           `json:"consecutive_successes"`
	LastError            string        `json:"last_error,omitempty"`
	LastLatency          time.Duration `json:"last_latency"`
	LastChecked          time.Time     `json:"last_checked"`
}

// SystemHealth aggregates subsystem probe reports into overall liveness/readiness status.
type SystemHealth struct {
	Status     Status            `json:"status"`
	Ready      bool              `json:"ready"`
	CheckedAt  time.Time         `json:"checked_at"`
	Components []ComponentReport `json:"components"`
}

type probeState struct {
	reg                  ProbeRegistration
	status               Status
	consecutiveFailures  int
	consecutiveSuccesses int
	lastError            string
	lastLatency          time.Duration
	lastChecked          time.Time
}

// Monitor executes registered health probes with timeout budgets and flap damping.
type Monitor struct {
	mu     sync.Mutex
	clock  ratelimit.Clock
	probes map[string]*probeState
}

// NewMonitor creates a subsystem health Monitor.
func NewMonitor(clock ratelimit.Clock) *Monitor {
	if clock == nil {
		clock = ratelimit.RealClock{}
	}
	return &Monitor{
		clock:  clock,
		probes: make(map[string]*probeState),
	}
}

// Register adds or updates a subsystem probe with validated defaults.
func (m *Monitor) Register(reg ProbeRegistration) error {
	if reg.Name == "" {
		return fmt.Errorf("probe name is required")
	}
	if reg.Check == nil {
		return fmt.Errorf("probe check function is required")
	}
	if reg.Timeout <= 0 {
		reg.Timeout = 2 * time.Second
	}
	if reg.FailureThreshold < 1 {
		reg.FailureThreshold = 2
	}
	if reg.RecoveryThreshold < 1 {
		reg.RecoveryThreshold = 2
	}

	m.mu.Lock()
	defer m.mu.Unlock()
	m.probes[reg.Name] = &probeState{
		reg:    reg,
		status: StatusHealthy,
	}
	return nil
}

// Unregister removes a probe by name.
func (m *Monitor) Unregister(name string) {
	m.mu.Lock()
	defer m.mu.Unlock()
	delete(m.probes, name)
}

// CheckAll runs all registered probes concurrently within their timeout budgets and computes aggregate SystemHealth.
func (m *Monitor) CheckAll(ctx context.Context) SystemHealth {
	m.mu.Lock()
	names := make([]string, 0, len(m.probes))
	regs := make(map[string]ProbeRegistration, len(m.probes))
	for name, ps := range m.probes {
		names = append(names, name)
		regs[name] = ps.reg
	}
	m.mu.Unlock()
	sort.Strings(names)

	type probeOutcome struct {
		name    string
		err     error
		latency time.Duration
	}

	results := make(chan probeOutcome, len(names))
	var wg sync.WaitGroup
	for _, name := range names {
		reg := regs[name]
		wg.Add(1)
		go func(r ProbeRegistration) {
			defer wg.Done()
			start := time.Now()
			probeCtx, cancel := context.WithTimeout(ctx, r.Timeout)
			defer cancel()

			done := make(chan error, 1)
			go func() {
				done <- r.Check(probeCtx)
			}()

			var err error
			select {
			case err = <-done:
			case <-probeCtx.Done():
				err = fmt.Errorf("probe %q timed out: %w", r.Name, probeCtx.Err())
			}
			results <- probeOutcome{
				name:    r.Name,
				err:     err,
				latency: time.Since(start),
			}
		}(reg)
	}
	wg.Wait()
	close(results)

	now := m.clock.Now()
	m.mu.Lock()
	defer m.mu.Unlock()

	for res := range results {
		ps, ok := m.probes[res.name]
		if !ok {
			continue
		}
		ps.lastChecked = now
		ps.lastLatency = res.latency
		if res.err != nil {
			ps.lastError = res.err.Error()
			ps.consecutiveFailures++
			ps.consecutiveSuccesses = 0
			if ps.consecutiveFailures >= ps.reg.FailureThreshold {
				if ps.reg.Critical {
					ps.status = StatusUnhealthy
				} else {
					ps.status = StatusDegraded
				}
			} else if ps.status == StatusHealthy {
				ps.status = StatusDegraded
			}
		} else {
			ps.lastError = ""
			ps.consecutiveSuccesses++
			ps.consecutiveFailures = 0
			if ps.status != StatusHealthy && ps.consecutiveSuccesses >= ps.reg.RecoveryThreshold {
				ps.status = StatusHealthy
			}
		}
	}

	return m.buildSummaryLocked(now)
}

// LastSnapshot returns the most recently computed health summary without re-executing probes.
func (m *Monitor) LastSnapshot() SystemHealth {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.buildSummaryLocked(m.clock.Now())
}

func (m *Monitor) buildSummaryLocked(checkedAt time.Time) SystemHealth {
	names := make([]string, 0, len(m.probes))
	for name := range m.probes {
		names = append(names, name)
	}
	sort.Strings(names)

	overall := StatusHealthy
	components := make([]ComponentReport, 0, len(names))
	for _, name := range names {
		ps := m.probes[name]
		components = append(components, ComponentReport{
			Name:                 ps.reg.Name,
			Critical:             ps.reg.Critical,
			Status:               ps.status,
			ConsecutiveFailures:  ps.consecutiveFailures,
			ConsecutiveSuccesses: ps.consecutiveSuccesses,
			LastError:            ps.lastError,
			LastLatency:          ps.lastLatency,
			LastChecked:          ps.lastChecked,
		})
		if ps.status == StatusUnhealthy {
			overall = StatusUnhealthy
		} else if ps.status == StatusDegraded && overall == StatusHealthy {
			overall = StatusDegraded
		}
	}

	return SystemHealth{
		Status:     overall,
		Ready:      overall != StatusUnhealthy,
		CheckedAt:  checkedAt,
		Components: components,
	}
}

// HealthAlert records a deduplicated status transition emitted by the Watchdog.
type HealthAlert struct {
	Timestamp  time.Time `json:"timestamp"`
	PrevStatus Status    `json:"prev_status"`
	NextStatus Status    `json:"next_status"`
	Summary    string    `json:"summary"`
}

// Watchdog runs periodic health checks against a Monitor, deduplicates state transitions,
// and retains a bounded history of status-change alerts.
type Watchdog struct {
	mu         sync.Mutex
	monitor    *Monitor
	interval   time.Duration
	maxAlerts  int
	lastStatus Status
	alerts     []HealthAlert
	checkCount uint64
	onAlert    func(HealthAlert)
}

// NewWatchdog creates a Watchdog polling mon every interval and keeping up to maxAlerts history entries.
func NewWatchdog(mon *Monitor, interval time.Duration, maxAlerts int, onAlert func(HealthAlert)) *Watchdog {
	if interval <= 0 {
		interval = 5 * time.Second
	}
	if maxAlerts <= 0 {
		maxAlerts = 100
	}
	return &Watchdog{
		monitor:    mon,
		interval:   interval,
		maxAlerts:  maxAlerts,
		lastStatus: StatusHealthy,
		onAlert:    onAlert,
	}
}

// RunOnce executes a single monitor sweep and emits an alert if overall system status changed.
func (w *Watchdog) RunOnce(ctx context.Context) SystemHealth {
	health := w.monitor.CheckAll(ctx)

	var emitted *HealthAlert
	w.mu.Lock()
	w.checkCount++
	if health.Status != w.lastStatus {
		alert := HealthAlert{
			Timestamp:  health.CheckedAt,
			PrevStatus: w.lastStatus,
			NextStatus: health.Status,
			Summary:    summarizeUnhealthy(health),
		}
		w.lastStatus = health.Status
		if len(w.alerts) >= w.maxAlerts {
			w.alerts = append(w.alerts[1:], alert)
		} else {
			w.alerts = append(w.alerts, alert)
		}
		emitted = &alert
	}
	cb := w.onAlert
	w.mu.Unlock()

	if emitted != nil && cb != nil {
		cb(*emitted)
	}
	return health
}

// Start runs the watchdog polling loop until ctx is cancelled.
func (w *Watchdog) Start(ctx context.Context) {
	ticker := time.NewTicker(w.interval)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			w.RunOnce(ctx)
		}
	}
}

// Alerts returns a copy of all recorded status-transition alerts.
func (w *Watchdog) Alerts() []HealthAlert {
	w.mu.Lock()
	defer w.mu.Unlock()
	out := make([]HealthAlert, len(w.alerts))
	copy(out, w.alerts)
	return out
}

// CheckCount returns total evaluations performed by the watchdog.
func (w *Watchdog) CheckCount() uint64 {
	w.mu.Lock()
	defer w.mu.Unlock()
	return w.checkCount
}

func summarizeUnhealthy(h SystemHealth) string {
	var failing []string
	for _, c := range h.Components {
		if c.Status != StatusHealthy {
			failing = append(failing, fmt.Sprintf("%s=%s", c.Name, c.Status))
		}
	}
	if len(failing) == 0 {
		return "all components healthy"
	}
	return fmt.Sprintf("affected components: %v", failing)
}
""",
    'internal/metrics/histogram.go': r"""package metrics

import (
	"fmt"
	"math"
	"sort"
	"sync"
	"time"
)

// DefaultLatencyBuckets provides standard millisecond latency upper bounds.
var DefaultLatencyBuckets = []float64{1, 2.5, 5, 10, 25, 50, 100, 250, 500, 1000, 2500, 5000}

// HistogramBucket represents a single cumulative histogram bucket boundary.
type HistogramBucket struct {
	UpperBound float64 `json:"le"`
	Cumulative uint64  `json:"cumulative"`
}

// HistogramSnapshot is an immutable point-in-time export of a Histogram.
type HistogramSnapshot struct {
	Count   uint64            `json:"count"`
	Sum     float64           `json:"sum"`
	Min     float64           `json:"min"`
	Max     float64           `json:"max"`
	Mean    float64           `json:"mean"`
	P50     float64           `json:"p50"`
	P95     float64           `json:"p95"`
	P99     float64           `json:"p99"`
	Buckets []HistogramBucket `json:"buckets"`
}

// Histogram records numeric observations across sorted upper-bound buckets with quantile interpolation.
type Histogram struct {
	mu     sync.RWMutex
	bounds []float64
	counts []uint64 // len == len(bounds) + 1; last element is +Inf overflow count
	total  uint64
	sum    float64
	min    float64
	max    float64
}

// NewHistogram builds a Histogram using sorted positive finite upper bounds.
func NewHistogram(bounds []float64) (*Histogram, error) {
	if len(bounds) == 0 {
		bounds = DefaultLatencyBuckets
	}
	cp := make([]float64, len(bounds))
	copy(cp, bounds)
	sort.Float64s(cp)
	for i := 0; i < len(cp); i++ {
		if math.IsNaN(cp[i]) || math.IsInf(cp[i], 0) {
			return nil, fmt.Errorf("histogram bound must be finite")
		}
		if i > 0 && cp[i] == cp[i-1] {
			return nil, fmt.Errorf("duplicate histogram bound %v", cp[i])
		}
	}
	return &Histogram{
		bounds: cp,
		counts: make([]uint64, len(cp)+1),
	}, nil
}

// Observe adds a single sample value v into the histogram.
func (h *Histogram) Observe(v float64) {
	if math.IsNaN(v) || math.IsInf(v, 0) {
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()

	idx := sort.SearchFloat64s(h.bounds, v)
	h.counts[idx]++
	if h.total == 0 {
		h.min = v
		h.max = v
	} else {
		if v < h.min {
			h.min = v
		}
		if v > h.max {
			h.max = v
		}
	}
	h.total++
	h.sum += v
}

// Count returns total observations recorded.
func (h *Histogram) Count() uint64 {
	h.mu.RLock()
	defer h.mu.RUnlock()
	return h.total
}

// Sum returns the sum of all observed values.
func (h *Histogram) Sum() float64 {
	h.mu.RLock()
	defer h.mu.RUnlock()
	return h.sum
}

// Quantile estimates the q-th quantile (q in [0, 1]) via linear bucket interpolation.
func (h *Histogram) Quantile(q float64) float64 {
	h.mu.RLock()
	defer h.mu.RUnlock()
	return h.quantileLocked(q)
}

func (h *Histogram) quantileLocked(q float64) float64 {
	if h.total == 0 {
		return 0
	}
	if q <= 0 {
		return h.min
	}
	if q >= 1 {
		return h.max
	}

	rank := q * float64(h.total)
	var cumulative uint64
	for i, bCount := range h.counts {
		prevCum := cumulative
		cumulative += bCount
		if float64(cumulative) < rank {
			continue
		}
		if i >= len(h.bounds) {
			return h.max
		}
		upper := h.bounds[i]
		lower := 0.0
		if i > 0 {
			lower = h.bounds[i-1]
		} else if h.min < lower {
			lower = h.min
		}
		if bCount == 0 {
			return upper
		}
		fraction := (rank - float64(prevCum)) / float64(bCount)
		est := lower + (upper-lower)*fraction
		if est < h.min {
			return h.min
		}
		if est > h.max {
			return h.max
		}
		return est
	}
	return h.max
}

// Merge adds all observations from other into h if both share identical bucket boundaries.
func (h *Histogram) Merge(other *Histogram) error {
	if other == nil {
		return nil
	}
	if h == other {
		return nil
	}
	other.mu.RLock()
	otherBounds := append([]float64(nil), other.bounds...)
	otherCounts := append([]uint64(nil), other.counts...)
	otherTotal := other.total
	otherSum := other.sum
	otherMin := other.min
	otherMax := other.max
	other.mu.RUnlock()

	h.mu.Lock()
	defer h.mu.Unlock()
	if len(h.bounds) != len(otherBounds) {
		return fmt.Errorf("cannot merge histograms with different bucket counts")
	}
	for i := range h.bounds {
		if h.bounds[i] != otherBounds[i] {
			return fmt.Errorf("cannot merge histograms with mismatched bound at index %d", i)
		}
	}
	if otherTotal == 0 {
		return nil
	}
	for i := range h.counts {
		h.counts[i] += otherCounts[i]
	}
	if h.total == 0 {
		h.min = otherMin
		h.max = otherMax
	} else {
		if otherMin < h.min {
			h.min = otherMin
		}
		if otherMax > h.max {
			h.max = otherMax
		}
	}
	h.total += otherTotal
	h.sum += otherSum
	return nil
}

// Reset zeroes all buckets and summary accumulators.
func (h *Histogram) Reset() {
	h.mu.Lock()
	defer h.mu.Unlock()
	for i := range h.counts {
		h.counts[i] = 0
	}
	h.total = 0
	h.sum = 0
	h.min = 0
	h.max = 0
}

// Snapshot creates a full read-only Snapshot including cumulative Prometheus-style buckets.
func (h *Histogram) Snapshot() HistogramSnapshot {
	h.mu.RLock()
	defer h.mu.RUnlock()

	buckets := make([]HistogramBucket, len(h.bounds))
	var cum uint64
	for i, bound := range h.bounds {
		cum += h.counts[i]
		buckets[i] = HistogramBucket{
			UpperBound: bound,
			Cumulative: cum,
		}
	}
	var mean float64
	if h.total > 0 {
		mean = h.sum / float64(h.total)
	}
	return HistogramSnapshot{
		Count:   h.total,
		Sum:     h.sum,
		Min:     h.min,
		Max:     h.max,
		Mean:    mean,
		P50:     h.quantileLocked(0.50),
		P95:     h.quantileLocked(0.95),
		P99:     h.quantileLocked(0.99),
		Buckets: buckets,
	}
}

// SLOTarget defines availability and latency percentile objectives for a service tier.
type SLOTarget struct {
	Name              string  `json:"name"`
	AvailabilityGoal  float64 `json:"availability_goal"` // e.g., 0.999
	MaxP99LatencyMs   float64 `json:"max_p99_latency_ms"`
	BurnAlertMultiple float64 `json:"burn_alert_multiple"` // e.g., 14.4x
}

// SLOReport summarizes error budget consumption, burn rate, and latency compliance.
type SLOReport struct {
	Name                  string  `json:"name"`
	TotalEvents           uint64  `json:"total_events"`
	ErrorEvents           uint64  `json:"error_events"`
	ObservedAvailability  float64 `json:"observed_availability"`
	ErrorBudgetRemaining  float64 `json:"error_budget_remaining"` // fraction in [0, 1]
	BurnRate              float64 `json:"burn_rate"`
	ObservedP99LatencyMs  float64 `json:"observed_p99_latency_ms"`
	AvailabilityCompliant bool    `json:"availability_compliant"`
	LatencyCompliant      bool    `json:"latency_compliant"`
	BurnAlertTriggered    bool    `json:"burn_alert_triggered"`
}

// EvaluateSLO computes an SLOReport from observed counts and a latency HistogramSnapshot.
func EvaluateSLO(target SLOTarget, totalEvents, errorEvents uint64, latency HistogramSnapshot) SLOReport {
	goal := target.AvailabilityGoal
	if goal <= 0 || goal >= 1 {
		goal = 0.99
	}
	allowedErrorRate := 1.0 - goal
	burnMultiple := target.BurnAlertMultiple
	if burnMultiple <= 0 {
		burnMultiple = 2.0
	}

	report := SLOReport{
		Name:                  target.Name,
		TotalEvents:           totalEvents,
		ErrorEvents:           errorEvents,
		ObservedAvailability:  1.0,
		ErrorBudgetRemaining:  1.0,
		ObservedP99LatencyMs:  latency.P99,
		AvailabilityCompliant: true,
		LatencyCompliant:      target.MaxP99LatencyMs <= 0 || latency.P99 <= target.MaxP99LatencyMs,
	}

	if totalEvents == 0 {
		return report
	}
	if errorEvents > totalEvents {
		errorEvents = totalEvents
	}

	errRate := float64(errorEvents) / float64(totalEvents)
	report.ObservedAvailability = 1.0 - errRate
	report.BurnRate = errRate / allowedErrorRate
	consumed := errRate / allowedErrorRate
	rem := 1.0 - consumed
	if rem < 0 {
		rem = 0
	}
	report.ErrorBudgetRemaining = rem
	report.AvailabilityCompliant = report.ObservedAvailability >= goal
	report.BurnAlertTriggered = report.BurnRate >= burnMultiple
	return report
}

type rateSample struct {
	at    time.Time
	value float64
}

// RollingRateTracker tracks event throughput (events/second) over a sliding duration window.
type RollingRateTracker struct {
	mu      sync.Mutex
	window  time.Duration
	samples []rateSample
}

// NewRollingRateTracker creates a tracker computing rates over window.
func NewRollingRateTracker(window time.Duration) *RollingRateTracker {
	if window <= 0 {
		window = time.Minute
	}
	return &RollingRateTracker{window: window}
}

// Record adds a weighted observation at timestamp now.
func (t *RollingRateTracker) Record(now time.Time, delta float64) {
	if delta <= 0 {
		return
	}
	t.mu.Lock()
	defer t.mu.Unlock()
	t.pruneLocked(now)
	t.samples = append(t.samples, rateSample{at: now, value: delta})
}

// RatePerSecond returns the average throughput per second over the sliding window.
func (t *RollingRateTracker) RatePerSecond(now time.Time) float64 {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.pruneLocked(now)
	var sum float64
	for _, s := range t.samples {
		sum += s.value
	}
	return sum / t.window.Seconds()
}

// TotalInWindow returns the total accumulated volume inside the active window.
func (t *RollingRateTracker) TotalInWindow(now time.Time) float64 {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.pruneLocked(now)
	var sum float64
	for _, s := range t.samples {
		sum += s.value
	}
	return sum
}

func (t *RollingRateTracker) pruneLocked(now time.Time) {
	cutoff := now.Add(-t.window)
	keep := 0
	for keep < len(t.samples) && t.samples[keep].at.Before(cutoff) {
		keep++
	}
	if keep > 0 {
		t.samples = append(t.samples[:0], t.samples[keep:]...)
	}
}
""",
    'internal/metrics/metrics_test.go': r"""package metrics

import (
	"fmt"
	"math"
	"strings"
	"sync"
	"testing"
	"time"
)

func TestHistogramQuantilesAndMerge(t *testing.T) {
	t.Parallel()
	bounds := []float64{10, 20, 50, 100}
	h1, err := NewHistogram(bounds)
	if err != nil {
		t.Fatalf("NewHistogram failed: %v", err)
	}
	h2, err := NewHistogram(bounds)
	if err != nil {
		t.Fatalf("NewHistogram h2 failed: %v", err)
	}

	for _, v := range []float64{5, 8, 15, 18, 25} {
		h1.Observe(v)
	}
	for _, v := range []float64{30, 45, 60, 80, 120} {
		h2.Observe(v)
	}

	if err := h1.Merge(h2); err != nil {
		t.Fatalf("Merge failed: %v", err)
	}
	snap := h1.Snapshot()
	if snap.Count != 10 {
		t.Fatalf("Count = %d, want 10", snap.Count)
	}
	if snap.Min != 5 || snap.Max != 120 {
		t.Fatalf("Min/Max = (%v, %v), want (5, 120)", snap.Min, snap.Max)
	}
	if snap.P50 < 20 || snap.P50 > 50 {
		t.Fatalf("P50 = %v, expected in [20, 50]", snap.P50)
	}
	if snap.P95 < 80 || snap.P95 > 120 {
		t.Fatalf("P95 = %v, expected in [80, 120]", snap.P95)
	}
}

func TestRegistryConcurrencyCardinalityAndExport(t *testing.T) {
	t.Parallel()
	reg := NewRegistry(10)

	var wg sync.WaitGroup
	for g := 0; g < 8; g++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 50; i++ {
				reg.IncCounter("jobs_submitted_total", Labels{"tenant_id": "t1", "priority": "high"})
				reg.ObserveHistogram("dispatch_latency_ms", Labels{"tenant_id": "t1"}, float64(i%25+1))
			}
		}()
	}
	wg.Wait()

	got := reg.CounterValue("jobs_submitted_total", Labels{"priority": "high", "tenant_id": "t1"})
	if got != 400 {
		t.Fatalf("counter = %v, want 400", got)
	}

	// Exceed cardinality guard (limit=10).
	for i := 0; i < 20; i++ {
		reg.SetGauge("dynamic_series", Labels{"idx": fmt.Sprintf("%d", i)}, float64(i))
	}
	if reg.DroppedSeriesCount() == 0 {
		t.Fatal("expected dropped series count > 0 when exceeding maxCardinality")
	}

	prom := reg.ExportPrometheus()
	if !strings.Contains(prom, `jobs_submitted_total{priority="high",tenant_id="t1"} 400`) {
		t.Fatalf("missing expected prometheus counter line in:\n%s", prom)
	}
	if !strings.Contains(prom, `dispatch_latency_ms_count{tenant_id="t1"} 400`) {
		t.Fatalf("missing expected histogram count line in:\n%s", prom)
	}

	summary := reg.TenantSummary("t1")
	if len(summary.Counters) != 1 || len(summary.Histograms) != 1 {
		t.Fatalf("unexpected TenantSummary: %+v", summary)
	}
}

func TestSLOEvaluatorAndRollingRateTracker(t *testing.T) {
	t.Parallel()
	h, err := NewHistogram([]float64{10, 50, 100, 500})
	if err != nil {
		t.Fatalf("NewHistogram failed: %v", err)
	}
	for i := 0; i < 95; i++ {
		h.Observe(20)
	}
	for i := 0; i < 5; i++ {
		h.Observe(80)
	}

	target := SLOTarget{
		Name:              "job-dispatch",
		AvailabilityGoal:  0.99,
		MaxP99LatencyMs:   100,
		BurnAlertMultiple: 2.0,
	}
	okReport := EvaluateSLO(target, 1000, 5, h.Snapshot())
	if !okReport.AvailabilityCompliant || !okReport.LatencyCompliant || okReport.BurnAlertTriggered {
		t.Fatalf("expected healthy SLO report, got %+v", okReport)
	}
	if math.Abs(okReport.ErrorBudgetRemaining-0.5) > 1e-6 {
		t.Fatalf("ErrorBudgetRemaining = %v, want 0.5", okReport.ErrorBudgetRemaining)
	}

	burnReport := EvaluateSLO(target, 1000, 30, h.Snapshot())
	if burnReport.AvailabilityCompliant || !burnReport.BurnAlertTriggered {
		t.Fatalf("expected burn alert on 3%% error rate vs 1%% budget, got %+v", burnReport)
	}

	tracker := NewRollingRateTracker(10 * time.Second)
	base := time.Date(2026, 3, 1, 12, 0, 0, 0, time.UTC)
	tracker.Record(base, 20)
	tracker.Record(base.Add(4*time.Second), 30)
	if r := tracker.RatePerSecond(base.Add(5 * time.Second)); math.Abs(r-5.0) > 1e-6 {
		t.Fatalf("RatePerSecond = %v, want 5.0", r)
	}
	if r := tracker.RatePerSecond(base.Add(11 * time.Second)); math.Abs(r-3.0) > 1e-6 {
		t.Fatalf("RatePerSecond after pruning oldest sample = %v, want 3.0", r)
	}
}
""",
    'internal/metrics/registry.go': r"""package metrics

import (
	"encoding/json"
	"fmt"
	"sort"
	"strconv"
	"strings"
	"sync"
)

const defaultMaxCardinality = 2000

// Labels represents key/value metric dimensions.
type Labels map[string]string

type metricEntry struct {
	name   string
	labels Labels
	key    string
}

type counterSeries struct {
	metricEntry
	value float64
}

type gaugeSeries struct {
	metricEntry
	value float64
}

type histogramSeries struct {
	metricEntry
	hist *Histogram
}

// TenantMetricsSummary rolls up counters and latency percentiles for a specific tenant.
type TenantMetricsSummary struct {
	TenantID   string                       `json:"tenant_id"`
	Counters   map[string]float64           `json:"counters"`
	Gauges     map[string]float64           `json:"gauges"`
	Histograms map[string]HistogramSnapshot `json:"histograms"`
}

// Registry is a thread-safe, cardinality-guarded metric collector supporting Prometheus and JSON export.
type Registry struct {
	mu             sync.RWMutex
	maxCardinality int
	counters       map[string]*counterSeries
	gauges         map[string]*gaugeSeries
	histograms     map[string]*histogramSeries
	droppedSeries  uint64
}

// NewRegistry creates a Registry enforcing a maximum total number of distinct metric series.
func NewRegistry(maxCardinality int) *Registry {
	if maxCardinality <= 0 {
		maxCardinality = defaultMaxCardinality
	}
	return &Registry{
		maxCardinality: maxCardinality,
		counters:       make(map[string]*counterSeries),
		gauges:         make(map[string]*gaugeSeries),
		histograms:     make(map[string]*histogramSeries),
	}
}

func canonicalMetricKey(name string, labels Labels) (string, Labels) {
	if len(labels) == 0 {
		return name, nil
	}
	keys := make([]string, 0, len(labels))
	cp := make(Labels, len(labels))
	for k, v := range labels {
		keys = append(keys, k)
		cp[k] = v
	}
	sort.Strings(keys)

	var sb strings.Builder
	sb.WriteString(name)
	sb.WriteByte('{')
	for i, k := range keys {
		if i > 0 {
			sb.WriteByte(',')
		}
		sb.WriteString(k)
		sb.WriteString(`="`)
		sb.WriteString(escapeLabelValue(cp[k]))
		sb.WriteByte('"')
	}
	sb.WriteByte('}')
	return sb.String(), cp
}

func escapeLabelValue(v string) string {
	r := strings.NewReplacer(`\`, `\\`, `"`, `\"`, "\n", `\n`)
	return r.Replace(v)
}

func (r *Registry) totalSeriesLocked() int {
	return len(r.counters) + len(r.gauges) + len(r.histograms)
}

// IncCounter increments a labeled counter by 1.
func (r *Registry) IncCounter(name string, labels Labels) {
	r.AddCounter(name, labels, 1)
}

// AddCounter adds delta (must be >= 0) to a labeled counter.
func (r *Registry) AddCounter(name string, labels Labels, delta float64) {
	if name == "" || delta < 0 {
		return
	}
	key, cp := canonicalMetricKey(name, labels)

	r.mu.Lock()
	defer r.mu.Unlock()
	if s, ok := r.counters[key]; ok {
		s.value += delta
		return
	}
	if r.totalSeriesLocked() >= r.maxCardinality {
		r.droppedSeries++
		return
	}
	r.counters[key] = &counterSeries{
		metricEntry: metricEntry{name: name, labels: cp, key: key},
		value:       delta,
	}
}

// CounterValue retrieves the current value of a counter series (0 if absent).
func (r *Registry) CounterValue(name string, labels Labels) float64 {
	key, _ := canonicalMetricKey(name, labels)
	r.mu.RLock()
	defer r.mu.RUnlock()
	if s, ok := r.counters[key]; ok {
		return s.value
	}
	return 0
}

// SetGauge sets the current value of a labeled gauge.
func (r *Registry) SetGauge(name string, labels Labels, value float64) {
	if name == "" {
		return
	}
	key, cp := canonicalMetricKey(name, labels)

	r.mu.Lock()
	defer r.mu.Unlock()
	if s, ok := r.gauges[key]; ok {
		s.value = value
		return
	}
	if r.totalSeriesLocked() >= r.maxCardinality {
		r.droppedSeries++
		return
	}
	r.gauges[key] = &gaugeSeries{
		metricEntry: metricEntry{name: name, labels: cp, key: key},
		value:       value,
	}
}

// AddGauge adjusts a gauge by delta (positive or negative).
func (r *Registry) AddGauge(name string, labels Labels, delta float64) {
	if name == "" {
		return
	}
	key, cp := canonicalMetricKey(name, labels)

	r.mu.Lock()
	defer r.mu.Unlock()
	if s, ok := r.gauges[key]; ok {
		s.value += delta
		return
	}
	if r.totalSeriesLocked() >= r.maxCardinality {
		r.droppedSeries++
		return
	}
	r.gauges[key] = &gaugeSeries{
		metricEntry: metricEntry{name: name, labels: cp, key: key},
		value:       delta,
	}
}

// GaugeValue returns the current gauge value (0 if absent).
func (r *Registry) GaugeValue(name string, labels Labels) float64 {
	key, _ := canonicalMetricKey(name, labels)
	r.mu.RLock()
	defer r.mu.RUnlock()
	if s, ok := r.gauges[key]; ok {
		return s.value
	}
	return 0
}

// ObserveHistogram records an observation in a labeled histogram series.
func (r *Registry) ObserveHistogram(name string, labels Labels, value float64) {
	if name == "" {
		return
	}
	key, cp := canonicalMetricKey(name, labels)

	r.mu.Lock()
	s, ok := r.histograms[key]
	if !ok {
		if r.totalSeriesLocked() >= r.maxCardinality {
			r.droppedSeries++
			r.mu.Unlock()
			return
		}
		hist, err := NewHistogram(DefaultLatencyBuckets)
		if err != nil {
			r.mu.Unlock()
			return
		}
		s = &histogramSeries{
			metricEntry: metricEntry{name: name, labels: cp, key: key},
			hist:        hist,
		}
		r.histograms[key] = s
	}
	r.mu.Unlock()
	s.hist.Observe(value)
}

// DroppedSeriesCount reports how many new series creations were rejected by the cardinality limit.
func (r *Registry) DroppedSeriesCount() uint64 {
	r.mu.RLock()
	defer r.mu.RUnlock()
	return r.droppedSeries
}

// ExportPrometheus renders all counters, gauges, and histograms in deterministic Prometheus text format.
func (r *Registry) ExportPrometheus() string {
	r.mu.RLock()
	defer r.mu.RUnlock()

	var sb strings.Builder

	cKeys := make([]string, 0, len(r.counters))
	for k := range r.counters {
		cKeys = append(cKeys, k)
	}
	sort.Strings(cKeys)
	for _, k := range cKeys {
		s := r.counters[k]
		sb.WriteString(s.key)
		sb.WriteByte(' ')
		sb.WriteString(strconv.FormatFloat(s.value, 'f', -1, 64))
		sb.WriteByte('\n')
	}

	gKeys := make([]string, 0, len(r.gauges))
	for k := range r.gauges {
		gKeys = append(gKeys, k)
	}
	sort.Strings(gKeys)
	for _, k := range gKeys {
		s := r.gauges[k]
		sb.WriteString(s.key)
		sb.WriteByte(' ')
		sb.WriteString(strconv.FormatFloat(s.value, 'f', -1, 64))
		sb.WriteByte('\n')
	}

	hKeys := make([]string, 0, len(r.histograms))
	for k := range r.histograms {
		hKeys = append(hKeys, k)
	}
	sort.Strings(hKeys)
	for _, k := range hKeys {
		s := r.histograms[k]
		snap := s.hist.Snapshot()
		for _, b := range snap.Buckets {
			bLabels := cloneWithLabel(s.labels, "le", strconv.FormatFloat(b.UpperBound, 'f', -1, 64))
			bKey, _ := canonicalMetricKey(s.name+"_bucket", bLabels)
			fmt.Fprintf(&sb, "%s %d\n", bKey, b.Cumulative)
		}
		infKey, _ := canonicalMetricKey(s.name+"_bucket", cloneWithLabel(s.labels, "le", "+Inf"))
		fmt.Fprintf(&sb, "%s %d\n", infKey, snap.Count)
		sumKey, _ := canonicalMetricKey(s.name+"_sum", s.labels)
		cntKey, _ := canonicalMetricKey(s.name+"_count", s.labels)
		fmt.Fprintf(&sb, "%s %s\n", sumKey, strconv.FormatFloat(snap.Sum, 'f', -1, 64))
		fmt.Fprintf(&sb, "%s %d\n", cntKey, snap.Count)
	}

	return sb.String()
}

func cloneWithLabel(base Labels, k, v string) Labels {
	out := make(Labels, len(base)+1)
	for bk, bv := range base {
		out[bk] = bv
	}
	out[k] = v
	return out
}

// TenantSummary aggregates metrics filtered by labels["tenant_id"] == tenantID.
func (r *Registry) TenantSummary(tenantID string) TenantMetricsSummary {
	r.mu.RLock()
	defer r.mu.RUnlock()

	summary := TenantMetricsSummary{
		TenantID:   tenantID,
		Counters:   make(map[string]float64),
		Gauges:     make(map[string]float64),
		Histograms: make(map[string]HistogramSnapshot),
	}
	for _, s := range r.counters {
		if s.labels["tenant_id"] == tenantID {
			summary.Counters[s.key] = s.value
		}
	}
	for _, s := range r.gauges {
		if s.labels["tenant_id"] == tenantID {
			summary.Gauges[s.key] = s.value
		}
	}
	for _, s := range r.histograms {
		if s.labels["tenant_id"] == tenantID {
			summary.Histograms[s.key] = s.hist.Snapshot()
		}
	}
	return summary
}

// ExportJSON returns a structured JSON representation of all registry metrics.
func (r *Registry) ExportJSON() ([]byte, error) {
	r.mu.RLock()
	defer r.mu.RUnlock()

	payload := struct {
		Counters      map[string]float64           `json:"counters"`
		Gauges        map[string]float64           `json:"gauges"`
		Histograms    map[string]HistogramSnapshot `json:"histograms"`
		DroppedSeries uint64                       `json:"dropped_series"`
	}{
		Counters:      make(map[string]float64, len(r.counters)),
		Gauges:        make(map[string]float64, len(r.gauges)),
		Histograms:    make(map[string]HistogramSnapshot, len(r.histograms)),
		DroppedSeries: r.droppedSeries,
	}
	for k, s := range r.counters {
		payload.Counters[k] = s.value
	}
	for k, s := range r.gauges {
		payload.Gauges[k] = s.value
	}
	for k, s := range r.histograms {
		payload.Histograms[k] = s.hist.Snapshot()
	}
	return json.Marshal(payload)
}
""",
    'internal/model/codec.go': r"""package model

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"hash/crc32"
	"io"
	"sort"
	"time"
)

const (
	snapshotMagic   uint32 = 0x4346534E // "CFSN"
	snapshotVersion uint16 = 1
	maxMapEntries          = 4096
	maxStringBytes         = 1 << 20 // 1 MiB
)

// EncodeCanonicalMap encodes a string map deterministically by sorted keys.
func EncodeCanonicalMap(m map[string]string) ([]byte, error) {
	if len(m) > maxMapEntries {
		return nil, WrapError(CodeInvalidInput, ErrInvalidInput, "map exceeds maximum entry limit")
	}
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)

	var buf bytes.Buffer
	if err := binary.Write(&buf, binary.BigEndian, uint32(len(keys))); err != nil {
		return nil, err
	}
	for _, k := range keys {
		v := m[k]
		if len(k) > maxStringBytes || len(v) > maxStringBytes {
			return nil, WrapError(CodeInvalidInput, ErrInvalidInput, "map entry exceeds maximum string length")
		}
		if err := writeLengthPrefixedString(&buf, k); err != nil {
			return nil, err
		}
		if err := writeLengthPrefixedString(&buf, v); err != nil {
			return nil, err
		}
	}
	return buf.Bytes(), nil
}

// DecodeCanonicalMap decodes a map previously serialized with EncodeCanonicalMap.
func DecodeCanonicalMap(data []byte) (map[string]string, error) {
	if len(data) == 0 {
		return nil, nil
	}
	r := bytes.NewReader(data)
	var count uint32
	if err := binary.Read(r, binary.BigEndian, &count); err != nil {
		return nil, WrapError(CodeCorruptWAL, ErrCorruptWAL, "truncated map entry count")
	}
	if count > maxMapEntries {
		return nil, WrapError(CodeCorruptWAL, ErrCorruptWAL, "corrupt map entry count exceeds limit")
	}
	out := make(map[string]string, count)
	for i := uint32(0); i < count; i++ {
		k, err := readLengthPrefixedString(r)
		if err != nil {
			return nil, err
		}
		v, err := readLengthPrefixedString(r)
		if err != nil {
			return nil, err
		}
		out[k] = v
	}
	if r.Len() != 0 {
		return nil, WrapError(CodeCorruptWAL, ErrCorruptWAL, "unexpected trailing bytes in canonical map")
	}
	return out, nil
}

func writeLengthPrefixedString(w *bytes.Buffer, s string) error {
	if err := binary.Write(w, binary.BigEndian, uint32(len(s))); err != nil {
		return err
	}
	_, err := w.WriteString(s)
	return err
}

func readLengthPrefixedString(r *bytes.Reader) (string, error) {
	var n uint32
	if err := binary.Read(r, binary.BigEndian, &n); err != nil {
		return "", WrapError(CodeCorruptWAL, ErrCorruptWAL, "truncated string length prefix")
	}
	if n > maxStringBytes || int(n) > r.Len() {
		return "", WrapError(CodeCorruptWAL, ErrCorruptWAL, "invalid string length prefix")
	}
	b := make([]byte, n)
	if _, err := io.ReadFull(r, b); err != nil {
		return "", WrapError(CodeCorruptWAL, ErrCorruptWAL, "truncated string payload")
	}
	return string(b), nil
}

// JobFingerprint returns a deterministic SHA-256 hex digest of a JobSpec's semantic content.
// IdempotencyKey is excluded so callers can detect payload drift for the same key.
func JobFingerprint(spec JobSpec) string {
	h := sha256.New()
	writeHashField(h, "id", string(spec.ID))
	writeHashField(h, "tenant", string(spec.TenantID))
	writeHashField(h, "workflow", string(spec.WorkflowID))
	writeHashField(h, "node", spec.NodeKey)
	writeHashField(h, "priority", spec.Priority.String())
	writeHashField(h, "cost", fmt.Sprintf("%d", spec.CostUnits))
	writeHashField(h, "timeout", fmt.Sprintf("%d", spec.Timeout.Nanoseconds()))
	writeHashField(h, "max_attempts", fmt.Sprintf("%d", spec.RetryPolicy.MaxAttempts))

	if encoded, err := EncodeCanonicalMap(spec.Payload); err == nil {
		_, _ = h.Write([]byte("payload:"))
		_, _ = h.Write(encoded)
	}
	if encoded, err := EncodeCanonicalMap(spec.Labels); err == nil {
		_, _ = h.Write([]byte("labels:"))
		_, _ = h.Write(encoded)
	}
	return hex.EncodeToString(h.Sum(nil))
}

func writeHashField(w io.Writer, key, val string) {
	_, _ = io.WriteString(w, key)
	_, _ = io.WriteString(w, "=")
	_, _ = io.WriteString(w, val)
	_, _ = io.WriteString(w, "\x00")
}

// EncodeJobSnapshot serializes a JobRecord into a CRC32-protected binary frame.
func EncodeJobSnapshot(rec *JobRecord) ([]byte, error) {
	if rec == nil {
		return nil, WrapError(CodeInvalidInput, ErrInvalidInput, "cannot encode nil job record")
	}
	body, err := json.Marshal(rec)
	if err != nil {
		return nil, fmt.Errorf("marshal job snapshot: %w", err)
	}

	var buf bytes.Buffer
	buf.Grow(4 + 2 + 4 + len(body) + 4)
	_ = binary.Write(&buf, binary.BigEndian, snapshotMagic)
	_ = binary.Write(&buf, binary.BigEndian, snapshotVersion)
	_ = binary.Write(&buf, binary.BigEndian, uint32(len(body)))
	_, _ = buf.Write(body)
	checksum := crc32.ChecksumIEEE(buf.Bytes())
	_ = binary.Write(&buf, binary.BigEndian, checksum)
	return buf.Bytes(), nil
}

// DecodeJobSnapshot validates framing and checksum before decoding a JobRecord snapshot.
func DecodeJobSnapshot(data []byte) (*JobRecord, error) {
	const headerLen = 4 + 2 + 4
	const footerLen = 4
	if len(data) < headerLen+footerLen {
		return nil, WrapError(CodeTruncatedWAL, ErrTruncatedRecord, "job snapshot shorter than header+checksum")
	}

	payloadEnd := len(data) - footerLen
	expectedCRC := binary.BigEndian.Uint32(data[payloadEnd:])
	actualCRC := crc32.ChecksumIEEE(data[:payloadEnd])
	if expectedCRC != actualCRC {
		return nil, WrapError(CodeCorruptWAL, ErrCorruptWAL, fmt.Sprintf("snapshot crc mismatch: got %08x want %08x", actualCRC, expectedCRC))
	}

	magic := binary.BigEndian.Uint32(data[0:4])
	if magic != snapshotMagic {
		return nil, WrapError(CodeCorruptWAL, ErrCorruptWAL, fmt.Sprintf("invalid snapshot magic %08x", magic))
	}
	ver := binary.BigEndian.Uint16(data[4:6])
	if ver != snapshotVersion {
		return nil, WrapError(CodeCorruptWAL, ErrCorruptWAL, fmt.Sprintf("unsupported snapshot version %d", ver))
	}
	bodyLen := binary.BigEndian.Uint32(data[6:10])
	if int(bodyLen) != payloadEnd-headerLen {
		return nil, WrapError(CodeCorruptWAL, ErrCorruptWAL, "snapshot body length mismatch")
	}

	var rec JobRecord
	if err := json.Unmarshal(data[headerLen:payloadEnd], &rec); err != nil {
		return nil, WrapError(CodeCorruptWAL, ErrCorruptWAL, fmt.Sprintf("unmarshal snapshot: %v", err))
	}
	return &rec, nil
}

// EncodeJobSpecJSON serializes a JobSpec deterministically for WAL event payloads.
func EncodeJobSpecJSON(spec JobSpec) ([]byte, error) {
	return json.Marshal(spec)
}

// DecodeJobSpecJSON parses a JobSpec from a WAL event payload.
func DecodeJobSpecJSON(data []byte) (JobSpec, error) {
	var spec JobSpec
	if err := json.Unmarshal(data, &spec); err != nil {
		return JobSpec{}, WrapError(CodeCorruptWAL, ErrCorruptWAL, fmt.Sprintf("decode job spec: %v", err))
	}
	return spec, nil
}

// CompletionPayload carries job completion/failure results inside WAL records.
type CompletionPayload struct {
	WorkerID   string            `json:"worker_id"`
	FenceToken uint64            `json:"fence_token"`
	Attempt    int               `json:"attempt"`
	Output     map[string]string `json:"output,omitempty"`
	ErrorMsg   string            `json:"error,omitempty"`
	NextRunAt  *time.Time        `json:"next_run_at,omitempty"`
}

// EncodeCompletionPayload marshals a CompletionPayload for WAL storage.
func EncodeCompletionPayload(p CompletionPayload) ([]byte, error) {
	return json.Marshal(p)
}

// DecodeCompletionPayload unmarshals a CompletionPayload from WAL storage.
func DecodeCompletionPayload(data []byte) (CompletionPayload, error) {
	var p CompletionPayload
	if err := json.Unmarshal(data, &p); err != nil {
		return CompletionPayload{}, WrapError(CodeCorruptWAL, ErrCorruptWAL, fmt.Sprintf("decode completion payload: %v", err))
	}
	return p, nil
}
""",
    'internal/model/errors.go': r"""package model

import (
	"errors"
	"fmt"
	"strings"
)

// ErrorCode classifies structured engine errors for API and telemetry mapping.
type ErrorCode string

const (
	CodeInvalidInput   ErrorCode = "INVALID_INPUT"
	CodeNotFound       ErrorCode = "NOT_FOUND"
	CodeConflict       ErrorCode = "CONFLICT"
	CodeQuotaExceeded  ErrorCode = "QUOTA_EXCEEDED"
	CodeStaleFence     ErrorCode = "STALE_FENCE"
	CodeLeaseExpired   ErrorCode = "LEASE_EXPIRED"
	CodeQueueFull      ErrorCode = "QUEUE_FULL"
	CodeCorruptWAL     ErrorCode = "CORRUPT_WAL"
	CodeTruncatedWAL   ErrorCode = "TRUNCATED_WAL"
	CodeCycleDetected  ErrorCode = "CYCLE_DETECTED"
	CodeCircuitOpen    ErrorCode = "CIRCUIT_OPEN"
	CodeWorkerDraining ErrorCode = "WORKER_DRAINING"
	CodeTenantDisabled ErrorCode = "TENANT_DISABLED"
	CodeInternal       ErrorCode = "INTERNAL"
)

// Sentinel errors checked via errors.Is across package boundaries.
var (
	ErrInvalidInput    = errors.New("invalid input")
	ErrNotFound        = errors.New("not found")
	ErrConflict        = errors.New("conflict")
	ErrQuotaExceeded   = errors.New("quota exceeded")
	ErrStaleFenceToken = errors.New("stale fence token")
	ErrLeaseExpired    = errors.New("lease expired")
	ErrQueueFull       = errors.New("queue full")
	ErrCorruptWAL      = errors.New("corrupt wal record")
	ErrTruncatedRecord = errors.New("truncated wal record")
	ErrCycleDetected   = errors.New("dag cycle detected")
	ErrCircuitOpen     = errors.New("circuit breaker open")
	ErrWorkerDraining  = errors.New("worker is draining")
	ErrTenantDisabled  = errors.New("tenant is disabled")
)

// EngineError wraps sentinel errors with a machine-readable ErrorCode, message, and metadata.
type EngineError struct {
	Code      ErrorCode
	Message   string
	Err       error
	Retryable bool
	Meta      map[string]string
}

// Error implements the error interface.
func (e *EngineError) Error() string {
	if e == nil {
		return "<nil>"
	}
	if e.Err != nil && e.Message != "" {
		return fmt.Sprintf("[%s] %s: %v", e.Code, e.Message, e.Err)
	}
	if e.Message != "" {
		return fmt.Sprintf("[%s] %s", e.Code, e.Message)
	}
	if e.Err != nil {
		return fmt.Sprintf("[%s] %v", e.Code, e.Err)
	}
	return string(e.Code)
}

// Unwrap returns the underlying sentinel or wrapped error.
func (e *EngineError) Unwrap() error {
	if e == nil {
		return nil
	}
	return e.Err
}

// WithMeta clones the EngineError and attaches a key/value metadata entry.
func (e *EngineError) WithMeta(key, value string) *EngineError {
	if e == nil {
		return nil
	}
	cp := *e
	cp.Meta = make(map[string]string, len(e.Meta)+1)
	for k, v := range e.Meta {
		cp.Meta[k] = v
	}
	cp.Meta[key] = value
	return &cp
}

// WrapError constructs an EngineError with automatic retryability classification.
func WrapError(code ErrorCode, sentinel error, msg string) *EngineError {
	return &EngineError{
		Code:      code,
		Message:   msg,
		Err:       sentinel,
		Retryable: isCodeRetryable(code),
	}
}

func isCodeRetryable(code ErrorCode) bool {
	switch code {
	case CodeQuotaExceeded, CodeQueueFull, CodeCircuitOpen, CodeWorkerDraining:
		return true
	default:
		return false
	}
}

// CodeOf extracts the ErrorCode from any error chain, falling back to sentinel mapping.
func CodeOf(err error) ErrorCode {
	if err == nil {
		return ""
	}
	var engErr *EngineError
	if errors.As(err, &engErr) && engErr.Code != "" {
		return engErr.Code
	}
	switch {
	case errors.Is(err, ErrInvalidInput):
		return CodeInvalidInput
	case errors.Is(err, ErrNotFound):
		return CodeNotFound
	case errors.Is(err, ErrStaleFenceToken):
		return CodeStaleFence
	case errors.Is(err, ErrLeaseExpired):
		return CodeLeaseExpired
	case errors.Is(err, ErrQuotaExceeded):
		return CodeQuotaExceeded
	case errors.Is(err, ErrConflict):
		return CodeConflict
	case errors.Is(err, ErrQueueFull):
		return CodeQueueFull
	case errors.Is(err, ErrCorruptWAL):
		return CodeCorruptWAL
	case errors.Is(err, ErrTruncatedRecord):
		return CodeTruncatedWAL
	case errors.Is(err, ErrCycleDetected):
		return CodeCycleDetected
	case errors.Is(err, ErrCircuitOpen):
		return CodeCircuitOpen
	case errors.Is(err, ErrWorkerDraining):
		return CodeWorkerDraining
	case errors.Is(err, ErrTenantDisabled):
		return CodeTenantDisabled
	default:
		return CodeInternal
	}
}

// IsRetryable reports whether the error indicates a transient condition safe to retry.
func IsRetryable(err error) bool {
	if err == nil {
		return false
	}
	var engErr *EngineError
	if errors.As(err, &engErr) {
		return engErr.Retryable
	}
	return isCodeRetryable(CodeOf(err))
}

// MultiError aggregates multiple non-nil validation or batch errors.
type MultiError struct {
	Errors []error
}

// Add appends a non-nil error to the aggregate.
func (m *MultiError) Add(err error) {
	if err == nil {
		return
	}
	var other *MultiError
	if errors.As(err, &other) {
		m.Errors = append(m.Errors, other.Errors...)
		return
	}
	m.Errors = append(m.Errors, err)
}

// ErrOrNil returns nil if no errors were collected, or the MultiError itself.
func (m *MultiError) ErrOrNil() error {
	if m == nil || len(m.Errors) == 0 {
		return nil
	}
	if len(m.Errors) == 1 {
		return m.Errors[0]
	}
	return m
}

// Error implements the error interface.
func (m *MultiError) Error() string {
	if m == nil || len(m.Errors) == 0 {
		return ""
	}
	parts := make([]string, len(m.Errors))
	for i, e := range m.Errors {
		parts[i] = e.Error()
	}
	return fmt.Sprintf("%d errors: %s", len(m.Errors), strings.Join(parts, "; "))
}

// Unwrap supports Go 1.20+ errors.Is / errors.As traversal over multi-errors.
func (m *MultiError) Unwrap() []error {
	if m == nil {
		return nil
	}
	return m.Errors
}
""",
    'internal/model/job.go': r"""package model

import (
	"fmt"
	"sort"
	"strings"
	"time"
)

// JobID uniquely identifies a job within the orchestrator.
type JobID string

// TenantID uniquely identifies an isolated tenant namespace.
type TenantID string

// WorkflowID uniquely identifies a parent workflow execution.
type WorkflowID string

// Priority defines scheduling urgency and burst-borrowing eligibility.
type Priority int

const (
	PriorityLow      Priority = 0
	PriorityNormal   Priority = 1
	PriorityHigh     Priority = 2
	PriorityCritical Priority = 3
)

// String returns the canonical lowercase representation of the priority.
func (p Priority) String() string {
	switch p {
	case PriorityLow:
		return "low"
	case PriorityNormal:
		return "normal"
	case PriorityHigh:
		return "high"
	case PriorityCritical:
		return "critical"
	default:
		return fmt.Sprintf("priority(%d)", int(p))
	}
}

// Valid reports whether the priority level is recognized.
func (p Priority) Valid() bool {
	return p >= PriorityLow && p <= PriorityCritical
}

// Weight returns the scheduling weight assigned to this priority tier.
func (p Priority) Weight() int {
	switch p {
	case PriorityLow:
		return 1
	case PriorityNormal:
		return 3
	case PriorityHigh:
		return 8
	case PriorityCritical:
		return 20
	default:
		return 1
	}
}

// ParsePriority parses a case-insensitive string priority into a Priority value.
func ParsePriority(raw string) (Priority, error) {
	switch strings.ToLower(strings.TrimSpace(raw)) {
	case "low":
		return PriorityLow, nil
	case "normal", "":
		return PriorityNormal, nil
	case "high":
		return PriorityHigh, nil
	case "critical":
		return PriorityCritical, nil
	default:
		return PriorityNormal, WrapError(CodeInvalidInput, ErrInvalidInput, fmt.Sprintf("unknown priority %q", raw))
	}
}

// JobState represents the lifecycle state of a job.
type JobState string

const (
	JobStatePending      JobState = "pending"
	JobStateQueued       JobState = "queued"
	JobStateLeased       JobState = "leased"
	JobStateRunning      JobState = "running"
	JobStateSucceeded    JobState = "succeeded"
	JobStateFailed       JobState = "failed"
	JobStateCancelled    JobState = "cancelled"
	JobStateDeadLettered JobState = "dead_lettered"
)

// IsTerminal reports whether the job state is terminal and cannot transition further.
func (s JobState) IsTerminal() bool {
	switch s {
	case JobStateSucceeded, JobStateCancelled, JobStateDeadLettered:
		return true
	default:
		return false
	}
}

// IsActive reports whether the job currently occupies execution capacity.
func (s JobState) IsActive() bool {
	return s == JobStateLeased || s == JobStateRunning
}

var validTransitions = map[JobState]map[JobState]bool{
	JobStatePending: {
		JobStateQueued:    true,
		JobStateCancelled: true,
	},
	JobStateQueued: {
		JobStateLeased:       true,
		JobStateCancelled:    true,
		JobStateDeadLettered: true,
	},
	JobStateLeased: {
		JobStateRunning:      true,
		JobStateSucceeded:    true,
		JobStateFailed:       true,
		JobStateQueued:       true,
		JobStateCancelled:    true,
		JobStateDeadLettered: true,
	},
	JobStateRunning: {
		JobStateSucceeded:    true,
		JobStateFailed:       true,
		JobStateQueued:       true,
		JobStateCancelled:    true,
		JobStateDeadLettered: true,
	},
	JobStateFailed: {
		JobStateQueued:       true,
		JobStateDeadLettered: true,
		JobStateCancelled:    true,
	},
	JobStateSucceeded:    {},
	JobStateCancelled:    {},
	JobStateDeadLettered: {},
}

// CanTransitionTo validates whether moving from the receiver state to next is legal.
func (s JobState) CanTransitionTo(next JobState) bool {
	targets, ok := validTransitions[s]
	if !ok {
		return false
	}
	return targets[next]
}

// RetryPolicy configures automatic retry behavior after transient job failures.
type RetryPolicy struct {
	MaxAttempts    int           `json:"max_attempts"`
	InitialBackoff time.Duration `json:"initial_backoff"`
	MaxBackoff     time.Duration `json:"max_backoff"`
	Multiplier     float64       `json:"multiplier"`
	JitterRatio    float64       `json:"jitter_ratio"`
}

// DefaultRetryPolicy returns safe production retry defaults.
func DefaultRetryPolicy() RetryPolicy {
	return RetryPolicy{
		MaxAttempts:    3,
		InitialBackoff: 500 * time.Millisecond,
		MaxBackoff:     30 * time.Second,
		Multiplier:     2.0,
		JitterRatio:    0.15,
	}
}

// Validate checks bounds and consistency of the retry policy.
func (rp RetryPolicy) Validate() error {
	if rp.MaxAttempts < 1 || rp.MaxAttempts > 100 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "retry max_attempts must be between 1 and 100")
	}
	if rp.InitialBackoff < 0 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "retry initial_backoff must be non-negative")
	}
	if rp.MaxBackoff < rp.InitialBackoff {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "retry max_backoff must be >= initial_backoff")
	}
	if rp.Multiplier < 1.0 || rp.Multiplier > 10.0 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "retry multiplier must be between 1.0 and 10.0")
	}
	if rp.JitterRatio < 0.0 || rp.JitterRatio > 1.0 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "retry jitter_ratio must be between 0.0 and 1.0")
	}
	return nil
}

// LeaseInfo describes an exclusive worker lease with a monotonic fencing token.
type LeaseInfo struct {
	JobID      JobID     `json:"job_id"`
	WorkerID   string    `json:"worker_id"`
	FenceToken uint64    `json:"fence_token"`
	Attempt    int       `json:"attempt"`
	AcquiredAt time.Time `json:"acquired_at"`
	ExpiresAt  time.Time `json:"expires_at"`
	RenewCount int       `json:"renew_count"`
}

// Clone returns an independent copy of the LeaseInfo.
func (l *LeaseInfo) Clone() *LeaseInfo {
	if l == nil {
		return nil
	}
	cp := *l
	return &cp
}

// IsExpired reports whether the lease is expired at the provided timestamp.
func (l *LeaseInfo) IsExpired(now time.Time) bool {
	if l == nil {
		return true
	}
	return !now.Before(l.ExpiresAt)
}

// Remaining returns the remaining lease TTL at now, clamped at zero.
func (l *LeaseInfo) Remaining(now time.Time) time.Duration {
	if l == nil {
		return 0
	}
	rem := l.ExpiresAt.Sub(now)
	if rem < 0 {
		return 0
	}
	return rem
}

// StateTransition records an auditable lifecycle transition for a job.
type StateTransition struct {
	From       JobState  `json:"from"`
	To         JobState  `json:"to"`
	At         time.Time `json:"at"`
	Reason     string    `json:"reason,omitempty"`
	FenceToken uint64    `json:"fence_token,omitempty"`
}

// JobSpec holds immutable submission attributes for a job.
type JobSpec struct {
	ID             JobID             `json:"id"`
	TenantID       TenantID          `json:"tenant_id"`
	WorkflowID     WorkflowID        `json:"workflow_id,omitempty"`
	NodeKey        string            `json:"node_key,omitempty"`
	Priority       Priority          `json:"priority"`
	Payload        map[string]string `json:"payload,omitempty"`
	Labels         map[string]string `json:"labels,omitempty"`
	CostUnits      int               `json:"cost_units"`
	Timeout        time.Duration     `json:"timeout"`
	RetryPolicy    RetryPolicy       `json:"retry_policy"`
	IdempotencyKey string            `json:"idempotency_key,omitempty"`
}

// Normalize applies default values to unset optional fields.
func (s *JobSpec) Normalize() {
	if s.CostUnits <= 0 {
		s.CostUnits = 1
	}
	if s.Timeout <= 0 {
		s.Timeout = 60 * time.Second
	}
	if s.RetryPolicy.MaxAttempts == 0 && s.RetryPolicy.Multiplier == 0 {
		s.RetryPolicy = DefaultRetryPolicy()
	}
}

// Validate checks required fields and limits on the job specification.
func (s JobSpec) Validate() error {
	if strings.TrimSpace(string(s.ID)) == "" {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "job id is required")
	}
	if len(s.ID) > 128 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "job id exceeds 128 bytes")
	}
	if strings.TrimSpace(string(s.TenantID)) == "" {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "tenant_id is required")
	}
	if !s.Priority.Valid() {
		return WrapError(CodeInvalidInput, ErrInvalidInput, fmt.Sprintf("invalid priority %d", s.Priority))
	}
	if s.CostUnits < 1 || s.CostUnits > 10000 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "cost_units must be between 1 and 10000")
	}
	if s.Timeout < 0 || s.Timeout > 24*time.Hour {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "timeout must be between 0 and 24h")
	}
	if len(s.Labels) > 64 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "job cannot have more than 64 labels")
	}
	for k, v := range s.Labels {
		if strings.TrimSpace(k) == "" || len(k) > 64 || len(v) > 256 {
			return WrapError(CodeInvalidInput, ErrInvalidInput, "invalid label key or value length")
		}
	}
	return s.RetryPolicy.Validate()
}

// Clone returns a deep copy of the JobSpec.
func (s JobSpec) Clone() JobSpec {
	cp := s
	if s.Payload != nil {
		cp.Payload = make(map[string]string, len(s.Payload))
		for k, v := range s.Payload {
			cp.Payload[k] = v
		}
	}
	if s.Labels != nil {
		cp.Labels = make(map[string]string, len(s.Labels))
		for k, v := range s.Labels {
			cp.Labels[k] = v
		}
	}
	return cp
}

// JobRecord represents the mutable runtime state of a job managed by the orchestrator.
type JobRecord struct {
	Spec           JobSpec           `json:"spec"`
	State          JobState          `json:"state"`
	Attempt        int               `json:"attempt"`
	ActiveLease    *LeaseInfo        `json:"active_lease,omitempty"`
	LastFenceToken uint64            `json:"last_fence_token"`
	CreatedAt      time.Time         `json:"created_at"`
	UpdatedAt      time.Time         `json:"updated_at"`
	StartedAt      *time.Time        `json:"started_at,omitempty"`
	CompletedAt    *time.Time        `json:"completed_at,omitempty"`
	ScheduledAt    time.Time         `json:"scheduled_at"`
	Output         map[string]string `json:"output,omitempty"`
	LastError      string            `json:"last_error,omitempty"`
	History        []StateTransition `json:"history,omitempty"`
}

// Clone returns a full deep copy of the JobRecord safe for concurrent read access.
func (r *JobRecord) Clone() *JobRecord {
	if r == nil {
		return nil
	}
	cp := *r
	cp.Spec = r.Spec.Clone()
	cp.ActiveLease = r.ActiveLease.Clone()
	if r.StartedAt != nil {
		t := *r.StartedAt
		cp.StartedAt = &t
	}
	if r.CompletedAt != nil {
		t := *r.CompletedAt
		cp.CompletedAt = &t
	}
	if r.Output != nil {
		cp.Output = make(map[string]string, len(r.Output))
		for k, v := range r.Output {
			cp.Output[k] = v
		}
	}
	if r.History != nil {
		cp.History = make([]StateTransition, len(r.History))
		copy(cp.History, r.History)
	}
	return &cp
}

// RecordTransition validates and applies a state transition to the JobRecord.
func (r *JobRecord) RecordTransition(next JobState, at time.Time, reason string, fence uint64) error {
	if !r.State.CanTransitionTo(next) {
		return WrapError(
			CodeConflict,
			ErrConflict,
			fmt.Sprintf("illegal state transition for job %s: %s -> %s", r.Spec.ID, r.State, next),
		)
	}
	prev := r.State
	r.State = next
	r.UpdatedAt = at
	if fence > r.LastFenceToken {
		r.LastFenceToken = fence
	}
	if (next == JobStateLeased || next == JobStateRunning) && r.StartedAt == nil {
		t := at
		r.StartedAt = &t
	}
	if next.IsTerminal() {
		t := at
		r.CompletedAt = &t
	}
	r.History = append(r.History, StateTransition{
		From:       prev,
		To:         next,
		At:         at,
		Reason:     reason,
		FenceToken: fence,
	})
	return nil
}

// CompletionRequest captures the outcome of a leased job attempt reported by a worker.
type CompletionRequest struct {
	JobID      JobID             `json:"job_id"`
	WorkerID   string            `json:"worker_id"`
	FenceToken uint64            `json:"fence_token"`
	Succeeded  bool              `json:"succeeded"`
	Output     map[string]string `json:"output,omitempty"`
	ErrorMsg   string            `json:"error,omitempty"`
}

// Validate verifies required structural fields on the completion request.
func (c CompletionRequest) Validate() error {
	if strings.TrimSpace(string(c.JobID)) == "" {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "job_id is required")
	}
	if strings.TrimSpace(c.WorkerID) == "" {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "worker_id is required")
	}
	return nil
}

// RenewLeaseRequest captures a worker heartbeat attempting to extend an active lease.
type RenewLeaseRequest struct {
	JobID      JobID         `json:"job_id"`
	WorkerID   string        `json:"worker_id"`
	FenceToken uint64        `json:"fence_token"`
	TTL        time.Duration `json:"ttl"`
}

// Validate verifies structural invariants on the lease renewal request.
func (r RenewLeaseRequest) Validate() error {
	if strings.TrimSpace(string(r.JobID)) == "" {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "job_id is required")
	}
	if strings.TrimSpace(r.WorkerID) == "" {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "worker_id is required")
	}
	if r.TTL <= 0 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "ttl must be positive")
	}
	return nil
}

// SortJobsDeterministic sorts job records by priority descending, creation time ascending, then ID ascending.
func SortJobsDeterministic(jobs []*JobRecord) {
	sort.Slice(jobs, func(i, j int) bool {
		if jobs[i].Spec.Priority != jobs[j].Spec.Priority {
			return jobs[i].Spec.Priority > jobs[j].Spec.Priority
		}
		if !jobs[i].CreatedAt.Equal(jobs[j].CreatedAt) {
			return jobs[i].CreatedAt.Before(jobs[j].CreatedAt)
		}
		return jobs[i].Spec.ID < jobs[j].Spec.ID
	})
}
""",
    'internal/model/model_test.go': r"""package model

import (
	"errors"
	"testing"
	"time"
)

func TestJobStateTransitions(t *testing.T) {
	t.Parallel()
	now := time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC)

	rec := &JobRecord{
		Spec: JobSpec{
			ID:          "job-1",
			TenantID:    "tenant-a",
			Priority:    PriorityNormal,
			CostUnits:   1,
			Timeout:     30 * time.Second,
			RetryPolicy: DefaultRetryPolicy(),
		},
		State:     JobStatePending,
		CreatedAt: now,
		UpdatedAt: now,
	}

	if err := rec.RecordTransition(JobStateQueued, now.Add(time.Second), "enqueued", 0); err != nil {
		t.Fatalf("pending->queued failed: %v", err)
	}
	if err := rec.RecordTransition(JobStateLeased, now.Add(2*time.Second), "dispatched", 4); err != nil {
		t.Fatalf("queued->leased failed: %v", err)
	}
	if rec.LastFenceToken != 4 {
		t.Fatalf("expected LastFenceToken=4, got %d", rec.LastFenceToken)
	}
	if rec.StartedAt == nil {
		t.Fatal("expected StartedAt to be populated on lease")
	}
	if err := rec.RecordTransition(JobStateSucceeded, now.Add(5*time.Second), "completed", 4); err != nil {
		t.Fatalf("leased->succeeded failed: %v", err)
	}
	if rec.CompletedAt == nil {
		t.Fatal("expected CompletedAt to be populated on terminal state")
	}
	if !rec.State.IsTerminal() {
		t.Fatal("expected Succeeded to be terminal")
	}
	if err := rec.RecordTransition(JobStateQueued, now.Add(6*time.Second), "illegal", 5); !errors.Is(err, ErrConflict) {
		t.Fatalf("expected ErrConflict on transition out of terminal state, got %v", err)
	}
}

func TestJobSpecValidationAndClone(t *testing.T) {
	t.Parallel()
	spec := JobSpec{
		ID:        "job-clone",
		TenantID:  "tenant-b",
		Priority:  PriorityHigh,
		Payload:   map[string]string{"k": "v1"},
		Labels:    map[string]string{"env": "prod"},
		CostUnits: 2,
	}
	spec.Normalize()
	if err := spec.Validate(); err != nil {
		t.Fatalf("expected valid spec, got %v", err)
	}

	cp := spec.Clone()
	cp.Payload["k"] = "mutated"
	cp.Labels["env"] = "staging"
	if spec.Payload["k"] != "v1" || spec.Labels["env"] != "prod" {
		t.Fatal("JobSpec.Clone did not deep copy maps")
	}

	bad := spec
	bad.ID = ""
	if err := bad.Validate(); !errors.Is(err, ErrInvalidInput) {
		t.Fatalf("expected ErrInvalidInput for empty ID, got %v", err)
	}

	badRetry := spec
	badRetry.RetryPolicy.Multiplier = 0.5
	if err := badRetry.Validate(); !errors.Is(err, ErrInvalidInput) {
		t.Fatalf("expected ErrInvalidInput for multiplier < 1, got %v", err)
	}
}

func TestPriorityParsingAndWeights(t *testing.T) {
	t.Parallel()
	cases := []struct {
		raw  string
		want Priority
	}{
		{"low", PriorityLow},
		{"NORMAL", PriorityNormal},
		{"", PriorityNormal},
		{" high ", PriorityHigh},
		{"Critical", PriorityCritical},
	}
	for _, tc := range cases {
		got, err := ParsePriority(tc.raw)
		if err != nil {
			t.Fatalf("ParsePriority(%q) error: %v", tc.raw, err)
		}
		if got != tc.want {
			t.Fatalf("ParsePriority(%q) = %v, want %v", tc.raw, got, tc.want)
		}
	}
	if _, err := ParsePriority("urgent"); !errors.Is(err, ErrInvalidInput) {
		t.Fatalf("expected ErrInvalidInput for unknown priority, got %v", err)
	}
	if PriorityCritical.Weight() <= PriorityHigh.Weight() || PriorityHigh.Weight() <= PriorityNormal.Weight() {
		t.Fatal("expected strictly increasing priority weights")
	}
}

func TestTenantRegistryLifecycle(t *testing.T) {
	t.Parallel()
	now := time.Date(2026, 3, 1, 12, 0, 0, 0, time.UTC)
	reg := NewTenantRegistry(func() time.Time { return now })

	cfg := TenantConfig{
		ID:     "acme",
		Name:   "Acme Corp",
		Tier:   TierEnterprise,
		Quota:  DefaultQuotaForTier(TierEnterprise),
		Labels: map[string]string{"region": "eu-west", "plan": "gold"},
	}
	if err := reg.Register(cfg); err != nil {
		t.Fatalf("Register failed: %v", err)
	}
	if err := reg.Register(cfg); !errors.Is(err, ErrConflict) {
		t.Fatalf("expected ErrConflict on duplicate register, got %v", err)
	}

	got, err := reg.Get("acme")
	if err != nil {
		t.Fatalf("Get failed: %v", err)
	}
	got.Labels["region"] = "mutated"
	again, _ := reg.Get("acme")
	if again.Labels["region"] != "eu-west" {
		t.Fatal("TenantRegistry.Get returned non-cloned labels")
	}

	if err := reg.SetDisabled("acme", true); err != nil {
		t.Fatalf("SetDisabled failed: %v", err)
	}
	disabledCfg, _ := reg.Get("acme")
	if !disabledCfg.Disabled {
		t.Fatal("expected tenant to be marked disabled")
	}

	matched := reg.FindByLabel(map[string]string{"region": "eu-west"})
	if len(matched) != 1 || matched[0].ID != "acme" {
		t.Fatalf("unexpected FindByLabel result: %+v", matched)
	}
}

func TestCanonicalCodecAndSnapshotIntegrity(t *testing.T) {
	t.Parallel()
	orig := map[string]string{"z": "last", "a": "first", "m": "middle"}
	enc1, err := EncodeCanonicalMap(orig)
	if err != nil {
		t.Fatalf("EncodeCanonicalMap failed: %v", err)
	}
	enc2, err := EncodeCanonicalMap(map[string]string{"a": "first", "m": "middle", "z": "last"})
	if err != nil {
		t.Fatalf("EncodeCanonicalMap second call failed: %v", err)
	}
	if string(enc1) != string(enc2) {
		t.Fatal("canonical map encoding is not deterministic")
	}
	dec, err := DecodeCanonicalMap(enc1)
	if err != nil {
		t.Fatalf("DecodeCanonicalMap failed: %v", err)
	}
	for k, v := range orig {
		if dec[k] != v {
			t.Fatalf("decoded[%s] = %q, want %q", k, dec[k], v)
		}
	}

	now := time.Date(2026, 3, 2, 8, 30, 0, 0, time.UTC)
	rec := &JobRecord{
		Spec: JobSpec{
			ID:          "snap-job",
			TenantID:    "t1",
			Priority:    PriorityCritical,
			Payload:     map[string]string{"task": "reindex"},
			CostUnits:   4,
			Timeout:     time.Minute,
			RetryPolicy: DefaultRetryPolicy(),
		},
		State:          JobStateLeased,
		Attempt:        2,
		LastFenceToken: 17,
		CreatedAt:      now,
		UpdatedAt:      now,
	}
	raw, err := EncodeJobSnapshot(rec)
	if err != nil {
		t.Fatalf("EncodeJobSnapshot failed: %v", err)
	}
	restored, err := DecodeJobSnapshot(raw)
	if err != nil {
		t.Fatalf("DecodeJobSnapshot failed: %v", err)
	}
	if restored.Spec.ID != rec.Spec.ID || restored.LastFenceToken != 17 || restored.Attempt != 2 {
		t.Fatalf("restored mismatch: %+v", restored)
	}

	raw[len(raw)-5] ^= 0xFF
	if _, err := DecodeJobSnapshot(raw); !errors.Is(err, ErrCorruptWAL) {
		t.Fatalf("expected ErrCorruptWAL on checksum corruption, got %v", err)
	}
}

func TestEngineErrorsAndFingerprint(t *testing.T) {
	t.Parallel()
	err := WrapError(CodeQuotaExceeded, ErrQuotaExceeded, "tenant rate limit").WithMeta("tenant", "t1")
	if !errors.Is(err, ErrQuotaExceeded) {
		t.Fatal("expected errors.Is(err, ErrQuotaExceeded)")
	}
	if CodeOf(err) != CodeQuotaExceeded {
		t.Fatalf("CodeOf = %s, want %s", CodeOf(err), CodeQuotaExceeded)
	}
	if !IsRetryable(err) {
		t.Fatal("expected quota exceeded to be retryable")
	}
	if IsRetryable(WrapError(CodeStaleFence, ErrStaleFenceToken, "stale")) {
		t.Fatal("stale fence token must not be retryable")
	}

	var multi MultiError
	multi.Add(ErrInvalidInput)
	multi.Add(ErrStaleFenceToken)
	agg := multi.ErrOrNil()
	if !errors.Is(agg, ErrInvalidInput) || !errors.Is(agg, ErrStaleFenceToken) {
		t.Fatal("MultiError did not match constituent sentinels")
	}

	s1 := JobSpec{ID: "j1", TenantID: "t1", Priority: PriorityHigh, CostUnits: 1, IdempotencyKey: "k1", Payload: map[string]string{"a": "1", "b": "2"}}
	s2 := JobSpec{ID: "j1", TenantID: "t1", Priority: PriorityHigh, CostUnits: 1, IdempotencyKey: "k2", Payload: map[string]string{"b": "2", "a": "1"}}
	if JobFingerprint(s1) != JobFingerprint(s2) {
		t.Fatal("JobFingerprint should ignore IdempotencyKey and map iteration order")
	}
	s2.Payload["a"] = "changed"
	if JobFingerprint(s1) == JobFingerprint(s2) {
		t.Fatal("JobFingerprint should change when payload changes")
	}
}
""",
    'internal/model/tenant.go': r"""package model

import (
	"fmt"
	"sort"
	"strings"
	"sync"
	"time"
)

// TenantTier represents a tenant's service level and resource isolation class.
type TenantTier string

const (
	TierFree       TenantTier = "free"
	TierStandard   TenantTier = "standard"
	TierEnterprise TenantTier = "enterprise"
	TierSystem     TenantTier = "system"
)

// Valid reports whether the tenant tier is a supported classification.
func (t TenantTier) Valid() bool {
	switch t {
	case TierFree, TierStandard, TierEnterprise, TierSystem:
		return true
	default:
		return false
	}
}

// FairShareWeight returns the scheduler weight granted to this tier.
func (t TenantTier) FairShareWeight() int {
	switch t {
	case TierFree:
		return 1
	case TierStandard:
		return 4
	case TierEnterprise:
		return 12
	case TierSystem:
		return 32
	default:
		return 1
	}
}

// QuotaProfile specifies rate-limiting, burst borrowing, and concurrency bounds for a tenant.
type QuotaProfile struct {
	RatePerSec       float64 `json:"rate_per_sec"`
	Burst            float64 `json:"burst"`
	MaxInFlight      int     `json:"max_in_flight"`
	AllowBurstBorrow bool    `json:"allow_burst_borrow"`
	MaxBurstBorrow   float64 `json:"max_burst_borrow"`
	MaxQueueDepth    int     `json:"max_queue_depth"`
}

// Validate checks that all quota profile bounds are valid and consistent.
func (q QuotaProfile) Validate() error {
	if q.RatePerSec < 0 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "rate_per_sec must be non-negative")
	}
	if q.Burst < 0 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "burst must be non-negative")
	}
	if q.MaxInFlight < 1 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "max_in_flight must be >= 1")
	}
	if q.MaxBurstBorrow < 0 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "max_burst_borrow must be non-negative")
	}
	if q.MaxQueueDepth < 0 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "max_queue_depth must be non-negative")
	}
	return nil
}

// DefaultQuotaForTier returns standard baseline quotas for a given tenant tier.
func DefaultQuotaForTier(tier TenantTier) QuotaProfile {
	switch tier {
	case TierFree:
		return QuotaProfile{
			RatePerSec:       5,
			Burst:            10,
			MaxInFlight:      4,
			AllowBurstBorrow: false,
			MaxBurstBorrow:   0,
			MaxQueueDepth:    50,
		}
	case TierStandard:
		return QuotaProfile{
			RatePerSec:       25,
			Burst:            50,
			MaxInFlight:      20,
			AllowBurstBorrow: true,
			MaxBurstBorrow:   15,
			MaxQueueDepth:    500,
		}
	case TierEnterprise:
		return QuotaProfile{
			RatePerSec:       150,
			Burst:            300,
			MaxInFlight:      120,
			AllowBurstBorrow: true,
			MaxBurstBorrow:   100,
			MaxQueueDepth:    5000,
		}
	case TierSystem:
		return QuotaProfile{
			RatePerSec:       1000,
			Burst:            2000,
			MaxInFlight:      500,
			AllowBurstBorrow: true,
			MaxBurstBorrow:   500,
			MaxQueueDepth:    20000,
		}
	default:
		return DefaultQuotaForTier(TierFree)
	}
}

// TenantConfig defines an onboarded tenant's metadata and resource policy.
type TenantConfig struct {
	ID        TenantID          `json:"id"`
	Name      string            `json:"name"`
	Tier      TenantTier        `json:"tier"`
	Quota     QuotaProfile      `json:"quota"`
	Labels    map[string]string `json:"labels,omitempty"`
	Disabled  bool              `json:"disabled"`
	CreatedAt time.Time         `json:"created_at"`
	UpdatedAt time.Time         `json:"updated_at"`
}

// Validate checks required tenant fields and nested quota constraints.
func (c TenantConfig) Validate() error {
	if strings.TrimSpace(string(c.ID)) == "" {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "tenant id is required")
	}
	if len(c.ID) > 96 {
		return WrapError(CodeInvalidInput, ErrInvalidInput, "tenant id exceeds 96 bytes")
	}
	if !c.Tier.Valid() {
		return WrapError(CodeInvalidInput, ErrInvalidInput, fmt.Sprintf("invalid tenant tier %q", c.Tier))
	}
	return c.Quota.Validate()
}

// Clone returns a deep copy of TenantConfig.
func (c TenantConfig) Clone() TenantConfig {
	cp := c
	if c.Labels != nil {
		cp.Labels = make(map[string]string, len(c.Labels))
		for k, v := range c.Labels {
			cp.Labels[k] = v
		}
	}
	return cp
}

// TenantRegistry stores and manages tenant configurations with thread-safe access.
type TenantRegistry struct {
	mu      sync.RWMutex
	tenants map[TenantID]TenantConfig
	nowFn   func() time.Time
}

// NewTenantRegistry creates an empty TenantRegistry.
func NewTenantRegistry(nowFn func() time.Time) *TenantRegistry {
	if nowFn == nil {
		nowFn = time.Now
	}
	return &TenantRegistry{
		tenants: make(map[TenantID]TenantConfig),
		nowFn:   nowFn,
	}
}

// Register adds a new tenant configuration, returning ErrConflict if it already exists.
func (r *TenantRegistry) Register(cfg TenantConfig) error {
	if err := cfg.Validate(); err != nil {
		return err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if _, exists := r.tenants[cfg.ID]; exists {
		return WrapError(CodeConflict, ErrConflict, fmt.Sprintf("tenant %s already registered", cfg.ID))
	}
	now := r.nowFn()
	if cfg.CreatedAt.IsZero() {
		cfg.CreatedAt = now
	}
	cfg.UpdatedAt = now
	r.tenants[cfg.ID] = cfg.Clone()
	return nil
}

// Upsert inserts or replaces a tenant configuration while preserving CreatedAt.
func (r *TenantRegistry) Upsert(cfg TenantConfig) error {
	if err := cfg.Validate(); err != nil {
		return err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	now := r.nowFn()
	if existing, ok := r.tenants[cfg.ID]; ok {
		cfg.CreatedAt = existing.CreatedAt
	} else if cfg.CreatedAt.IsZero() {
		cfg.CreatedAt = now
	}
	cfg.UpdatedAt = now
	r.tenants[cfg.ID] = cfg.Clone()
	return nil
}

// Get retrieves a cloned TenantConfig by ID.
func (r *TenantRegistry) Get(id TenantID) (TenantConfig, error) {
	r.mu.RLock()
	defer r.mu.RUnlock()
	cfg, ok := r.tenants[id]
	if !ok {
		return TenantConfig{}, WrapError(CodeNotFound, ErrNotFound, fmt.Sprintf("tenant %s not found", id))
	}
	return cfg.Clone(), nil
}

// SetDisabled toggles whether a tenant is permitted to submit new work.
func (r *TenantRegistry) SetDisabled(id TenantID, disabled bool) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	cfg, ok := r.tenants[id]
	if !ok {
		return WrapError(CodeNotFound, ErrNotFound, fmt.Sprintf("tenant %s not found", id))
	}
	cfg.Disabled = disabled
	cfg.UpdatedAt = r.nowFn()
	r.tenants[id] = cfg
	return nil
}

// UpdateQuota replaces the QuotaProfile for an existing tenant.
func (r *TenantRegistry) UpdateQuota(id TenantID, quota QuotaProfile) error {
	if err := quota.Validate(); err != nil {
		return err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	cfg, ok := r.tenants[id]
	if !ok {
		return WrapError(CodeNotFound, ErrNotFound, fmt.Sprintf("tenant %s not found", id))
	}
	cfg.Quota = quota
	cfg.UpdatedAt = r.nowFn()
	r.tenants[id] = cfg
	return nil
}

// List returns all registered tenants sorted deterministically by TenantID.
func (r *TenantRegistry) List() []TenantConfig {
	r.mu.RLock()
	defer r.mu.RUnlock()
	out := make([]TenantConfig, 0, len(r.tenants))
	for _, cfg := range r.tenants {
		out = append(out, cfg.Clone())
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].ID < out[j].ID
	})
	return out
}

// FindByLabel returns tenants matching all provided key/value label constraints.
func (r *TenantRegistry) FindByLabel(selector map[string]string) []TenantConfig {
	r.mu.RLock()
	defer r.mu.RUnlock()
	var out []TenantConfig
	for _, cfg := range r.tenants {
		matched := true
		for k, v := range selector {
			if cfg.Labels[k] != v {
				matched = false
				break
			}
		}
		if matched {
			out = append(out, cfg.Clone())
		}
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].ID < out[j].ID
	})
	return out
}

// Count returns the total number of registered tenants.
func (r *TenantRegistry) Count() int {
	r.mu.RLock()
	defer r.mu.RUnlock()
	return len(r.tenants)
}
""",
    'internal/ratelimit/leaky_bucket.go': r"""package ratelimit

import (
	"fmt"
	"math"
	"sync"
	"time"
)

// LeakyBucketMetrics captures queue depth and pacing statistics for a LeakyBucket.
type LeakyBucketMetrics struct {
	LeakRatePerSec float64       `json:"leak_rate_per_sec"`
	Capacity       float64       `json:"capacity"`
	Level          float64       `json:"level"`
	DrainETA       time.Duration `json:"drain_eta"`
	Accepted       uint64        `json:"accepted"`
	Overflowed     uint64        `json:"overflowed"`
}

// LeakyBucket smooths bursty workloads into a deterministic outflow rate with bounded queue capacity.
type LeakyBucket struct {
	mu         sync.Mutex
	leakRate   float64
	capacity   float64
	level      float64
	lastLeak   time.Time
	accepted   uint64
	overflowed uint64
}

// NewLeakyBucket creates a LeakyBucket draining at leakRate units/sec with the given queue capacity.
func NewLeakyBucket(leakRate, capacity float64, start time.Time) (*LeakyBucket, error) {
	if leakRate <= 0 {
		return nil, fmt.Errorf("leak rate must be positive")
	}
	if capacity <= 0 {
		return nil, fmt.Errorf("capacity must be positive")
	}
	return &LeakyBucket{
		leakRate: leakRate,
		capacity: capacity,
		lastLeak: start,
	}, nil
}

func (l *LeakyBucket) leakLocked(now time.Time) {
	if l.lastLeak.IsZero() {
		l.lastLeak = now
		return
	}
	if now.After(l.lastLeak) {
		elapsed := now.Sub(l.lastLeak).Seconds()
		l.level = math.Max(0, l.level-elapsed*l.leakRate)
		l.lastLeak = now
	}
}

// Offer enqueues work units into the leaky bucket.
// It returns (pacingDelay, true) if accepted, or (0, false) if capacity would overflow.
func (l *LeakyBucket) Offer(now time.Time, units float64) (time.Duration, bool) {
	if units <= 0 {
		return 0, true
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	l.leakLocked(now)
	if l.level+units > l.capacity+1e-9 {
		l.overflowed++
		return 0, false
	}
	delaySecs := l.level / l.leakRate
	l.level += units
	l.accepted++
	return time.Duration(math.Round(delaySecs * float64(time.Second))), true
}

// PendingLevel returns the current un-drained water level in the bucket.
func (l *LeakyBucket) PendingLevel(now time.Time) float64 {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.leakLocked(now)
	return l.level
}

// DrainEstimate returns the duration needed for the bucket to empty completely.
func (l *LeakyBucket) DrainEstimate(now time.Time) time.Duration {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.leakLocked(now)
	if l.level <= 0 {
		return 0
	}
	return time.Duration(math.Ceil((l.level / l.leakRate) * float64(time.Second)))
}

// SetRate updates leak rate and capacity dynamically without losing current queued level (clamped to new capacity).
func (l *LeakyBucket) SetRate(now time.Time, leakRate, capacity float64) error {
	if leakRate <= 0 || capacity <= 0 {
		return fmt.Errorf("leak rate and capacity must be positive")
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	l.leakLocked(now)
	l.leakRate = leakRate
	l.capacity = capacity
	if l.level > capacity {
		l.level = capacity
	}
	return nil
}

// Metrics returns a consistent diagnostic snapshot of the leaky bucket.
func (l *LeakyBucket) Metrics(now time.Time) LeakyBucketMetrics {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.leakLocked(now)
	var eta time.Duration
	if l.level > 0 {
		eta = time.Duration(math.Ceil((l.level / l.leakRate) * float64(time.Second)))
	}
	return LeakyBucketMetrics{
		LeakRatePerSec: l.leakRate,
		Capacity:       l.capacity,
		Level:          l.level,
		DrainETA:       eta,
		Accepted:       l.accepted,
		Overflowed:     l.overflowed,
	}
}
""",
    'internal/ratelimit/quota_manager.go': r"""package ratelimit

import (
	"fmt"
	"sort"
	"sync"
	"sync/atomic"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

// GlobalQuotaConfig defines system-wide burst pool and concurrency safeguards.
type GlobalQuotaConfig struct {
	BurstPoolRate     float64       `json:"burst_pool_rate"`
	BurstPoolCapacity float64       `json:"burst_pool_capacity"`
	GlobalMaxInFlight int           `json:"global_max_in_flight"`
	IdleBucketTTL     time.Duration `json:"idle_bucket_ttl"`
}

// DefaultGlobalQuotaConfig returns baseline multi-tenant global quota limits.
func DefaultGlobalQuotaConfig() GlobalQuotaConfig {
	return GlobalQuotaConfig{
		BurstPoolRate:     200,
		BurstPoolCapacity: 500,
		GlobalMaxInFlight: 1000,
		IdleBucketTTL:     15 * time.Minute,
	}
}

// Reservation represents an acquired concurrency + rate-limit lease for a submitted job.
type Reservation struct {
	ID             string         `json:"id"`
	TenantID       model.TenantID `json:"tenant_id"`
	Units          int            `json:"units"`
	TenantTokens   float64        `json:"tenant_tokens"`
	BorrowedTokens float64        `json:"borrowed_tokens"`
	AcquiredAt     time.Time      `json:"acquired_at"`
}

// TenantUsageSnapshot summarizes real-time quota utilization for a single tenant.
type TenantUsageSnapshot struct {
	TenantID           model.TenantID `json:"tenant_id"`
	InFlight           int            `json:"in_flight"`
	MaxInFlight        int            `json:"max_in_flight"`
	AvailableTokens    float64        `json:"available_tokens"`
	BurstCapacity      float64        `json:"burst_capacity"`
	BurstBorrowedTotal float64        `json:"burst_borrowed_total"`
	RejectedCount      uint64         `json:"rejected_count"`
	LastActivity       time.Time      `json:"last_activity"`
}

// GlobalUsageSnapshot summarizes cluster-wide concurrency and burst pool state.
type GlobalUsageSnapshot struct {
	GlobalInFlight      int     `json:"global_in_flight"`
	GlobalMaxInFlight   int     `json:"global_max_in_flight"`
	BurstPoolAvailable  float64 `json:"burst_pool_available"`
	BurstPoolCapacity   float64 `json:"burst_pool_capacity"`
	ActiveTenantBuckets int     `json:"active_tenant_buckets"`
	ActiveReservations  int     `json:"active_reservations"`
}

type tenantQuotaState struct {
	profile            model.QuotaProfile
	bucket             *TokenBucket
	inFlight           int
	burstBorrowedTotal float64
	rejectedCount      uint64
	lastActivity       time.Time
}

// QuotaManager enforces per-tenant and global rate limits, weighted burst borrowing,
// and in-flight concurrency bounds across multi-tenant workloads.
type QuotaManager struct {
	mu             sync.Mutex
	clock          Clock
	globalCfg      GlobalQuotaConfig
	globalBurst    *TokenBucket
	globalInFlight int
	tenants        map[model.TenantID]*tenantQuotaState
	resSeq         atomic.Uint64
}

// NewQuotaManager creates a QuotaManager backed by the provided GlobalQuotaConfig and Clock.
func NewQuotaManager(cfg GlobalQuotaConfig, clock Clock) *QuotaManager {
	if clock == nil {
		clock = RealClock{}
	}
	if cfg.GlobalMaxInFlight <= 0 {
		cfg.GlobalMaxInFlight = DefaultGlobalQuotaConfig().GlobalMaxInFlight
	}
	if cfg.IdleBucketTTL <= 0 {
		cfg.IdleBucketTTL = DefaultGlobalQuotaConfig().IdleBucketTTL
	}
	now := clock.Now()
	return &QuotaManager{
		clock:       clock,
		globalCfg:   cfg,
		globalBurst: NewTokenBucket(cfg.BurstPoolRate, cfg.BurstPoolCapacity, now),
		tenants:     make(map[model.TenantID]*tenantQuotaState),
	}
}

// ConfigureTenant registers or updates the QuotaProfile for a tenant.
func (m *QuotaManager) ConfigureTenant(tenantID model.TenantID, profile model.QuotaProfile) error {
	if tenantID == "" {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "tenant_id is required")
	}
	if err := profile.Validate(); err != nil {
		return err
	}
	m.mu.Lock()
	defer m.mu.Unlock()

	now := m.clock.Now()
	st, exists := m.tenants[tenantID]
	if !exists {
		m.tenants[tenantID] = &tenantQuotaState{
			profile:      profile,
			bucket:       NewTokenBucket(profile.RatePerSec, profile.Burst, now),
			lastActivity: now,
		}
		return nil
	}
	st.profile = profile
	st.bucket.SetRate(now, profile.RatePerSec, profile.Burst)
	st.lastActivity = now
	return nil
}

// Acquire validates rate limits and concurrency quotas for a tenant request and returns a Reservation.
func (m *QuotaManager) Acquire(tenantID model.TenantID, priority model.Priority, units int) (Reservation, error) {
	if tenantID == "" || units < 1 {
		return Reservation{}, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "tenant_id and positive units are required")
	}

	m.mu.Lock()
	defer m.mu.Unlock()

	st, ok := m.tenants[tenantID]
	if !ok {
		return Reservation{}, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("tenant %s has no configured quota", tenantID))
	}

	now := m.clock.Now()
	cost := float64(units)
	var tenantTaken float64
	var borrowed float64

	if st.bucket.AllowN(now, cost) {
		tenantTaken = cost
	} else if st.profile.AllowBurstBorrow && priority >= model.PriorityHigh && m.globalBurst.AllowN(now, cost) {
		borrowed = cost
		st.burstBorrowedTotal += borrowed
	} else {
		st.rejectedCount++
		return Reservation{}, model.WrapError(
			model.CodeQuotaExceeded,
			model.ErrQuotaExceeded,
			fmt.Sprintf("tenant %s rate limit exceeded for cost %d", tenantID, units),
		).WithMeta("tenant_id", string(tenantID))
	}

	if st.inFlight+units > st.profile.MaxInFlight {
		st.rejectedCount++
		return Reservation{}, model.WrapError(
			model.CodeQuotaExceeded,
			model.ErrQuotaExceeded,
			fmt.Sprintf("tenant %s in-flight limit %d reached", tenantID, st.profile.MaxInFlight),
		).WithMeta("tenant_id", string(tenantID))
	}
	if m.globalInFlight+units > m.globalCfg.GlobalMaxInFlight {
		st.rejectedCount++
		return Reservation{}, model.WrapError(
			model.CodeQuotaExceeded,
			model.ErrQuotaExceeded,
			fmt.Sprintf("global in-flight limit %d reached", m.globalCfg.GlobalMaxInFlight),
		).WithMeta("tenant_id", string(tenantID))
	}

	st.inFlight += units
	m.globalInFlight += units
	st.lastActivity = now

	seq := m.resSeq.Add(1)
	res := Reservation{
		ID:             fmt.Sprintf("res-%s-%d", tenantID, seq),
		TenantID:       tenantID,
		Units:          units,
		TenantTokens:   tenantTaken,
		BorrowedTokens: borrowed,
		AcquiredAt:     now,
	}
	return res, nil
}

// Release releases in-flight concurrency capacity associated with a previously acquired Reservation.
// Returns true if the reservation was active and released, or false if unknown or already released.
func (m *QuotaManager) Release(res Reservation) bool {
	if res.ID == "" || res.TenantID == "" || res.Units <= 0 {
		return false
	}
	m.mu.Lock()
	defer m.mu.Unlock()

	st, ok := m.tenants[res.TenantID]
	if !ok {
		return false
	}
	st.inFlight -= res.Units
	m.globalInFlight -= res.Units
	st.lastActivity = m.clock.Now()
	return true
}

// EvictIdle removes idle tenant buckets that have zero in-flight work and have exceeded IdleBucketTTL.
func (m *QuotaManager) EvictIdle() int {
	m.mu.Lock()
	defer m.mu.Unlock()

	now := m.clock.Now()
	evicted := 0
	for id, st := range m.tenants {
		if st.inFlight > 0 {
			continue
		}
		if now.Sub(st.lastActivity) >= m.globalCfg.IdleBucketTTL {
			delete(m.tenants, id)
			evicted++
		}
	}
	return evicted
}

// Snapshot returns current quota usage metrics for a single tenant.
func (m *QuotaManager) Snapshot(tenantID model.TenantID) (TenantUsageSnapshot, error) {
	m.mu.Lock()
	defer m.mu.Unlock()

	st, ok := m.tenants[tenantID]
	if !ok {
		return TenantUsageSnapshot{}, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("tenant %s not configured", tenantID))
	}
	now := m.clock.Now()
	return TenantUsageSnapshot{
		TenantID:           tenantID,
		InFlight:           st.inFlight,
		MaxInFlight:        st.profile.MaxInFlight,
		AvailableTokens:    st.bucket.Available(now),
		BurstCapacity:      st.profile.Burst,
		BurstBorrowedTotal: st.burstBorrowedTotal,
		RejectedCount:      st.rejectedCount,
		LastActivity:       st.lastActivity,
	}, nil
}

// GlobalSnapshot returns cluster-wide in-flight and burst pool utilization metrics.
func (m *QuotaManager) GlobalSnapshot() GlobalUsageSnapshot {
	m.mu.Lock()
	defer m.mu.Unlock()

	now := m.clock.Now()
	return GlobalUsageSnapshot{
		GlobalInFlight:      m.globalInFlight,
		GlobalMaxInFlight:   m.globalCfg.GlobalMaxInFlight,
		BurstPoolAvailable:  m.globalBurst.Available(now),
		BurstPoolCapacity:   m.globalCfg.BurstPoolCapacity,
		ActiveTenantBuckets: len(m.tenants),
		ActiveReservations:  m.globalInFlight,
	}
}

// ListTenants returns sorted TenantUsageSnapshot records across all configured tenants.
func (m *QuotaManager) ListTenants() []TenantUsageSnapshot {
	m.mu.Lock()
	defer m.mu.Unlock()

	now := m.clock.Now()
	out := make([]TenantUsageSnapshot, 0, len(m.tenants))
	for id, st := range m.tenants {
		out = append(out, TenantUsageSnapshot{
			TenantID:           id,
			InFlight:           st.inFlight,
			MaxInFlight:        st.profile.MaxInFlight,
			AvailableTokens:    st.bucket.Available(now),
			BurstCapacity:      st.profile.Burst,
			BurstBorrowedTotal: st.burstBorrowedTotal,
			RejectedCount:      st.rejectedCount,
			LastActivity:       st.lastActivity,
		})
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].TenantID < out[j].TenantID
	})
	return out
}
""",
    'internal/ratelimit/ratelimit_test.go': r"""package ratelimit

import (
	"errors"
	"math"
	"testing"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

func TestTokenBucketRefillAndReserve(t *testing.T) {
	t.Parallel()
	start := time.Date(2026, 3, 1, 0, 0, 0, 0, time.UTC)
	tb := NewTokenBucket(10, 20, start)

	if !tb.AllowN(start, 15) {
		t.Fatal("expected initial burst of 15 to succeed")
	}
	if tb.AllowN(start, 6) {
		t.Fatal("expected 6 tokens to fail with only 5 remaining")
	}
	wait, ok := tb.ReserveDuration(start, 10)
	if !ok || wait != 500*time.Millisecond {
		t.Fatalf("ReserveDuration(10) = (%v, %v), want (500ms, true)", wait, ok)
	}

	later := start.Add(500 * time.Millisecond)
	if !tb.AllowN(later, 10) {
		t.Fatal("expected 10 tokens to be available after 500ms refill")
	}
	tb.ReturnTokens(later, 4)
	if got := tb.Available(later); math.Abs(got-4) > 1e-6 {
		t.Fatalf("Available = %v, want 4", got)
	}
}

func TestSlidingWindowLimiterInterpolation(t *testing.T) {
	t.Parallel()
	sw, err := NewSlidingWindowLimiter(10*time.Second, 10, 10)
	if err != nil {
		t.Fatalf("NewSlidingWindowLimiter failed: %v", err)
	}
	base := time.Date(2026, 3, 1, 0, 0, 0, 0, time.UTC)
	for i := 0; i < 6; i++ {
		if !sw.Allow(base, 1) {
			t.Fatalf("event %d at t=0 should be allowed", i)
		}
	}
	t5 := base.Add(5 * time.Second)
	for i := 0; i < 4; i++ {
		if !sw.Allow(t5, 1) {
			t.Fatalf("event %d at t=5s should be allowed", i)
		}
	}
	if sw.Allow(t5, 1) {
		t.Fatal("11th event within 10s window should be denied")
	}

	// At t=10.5s, half of the t=0 bucket has aged out (6 * 0.5 = 3 + 4 = 7 used, 3 remaining).
	t105 := base.Add(10500 * time.Millisecond)
	if rem := sw.Remaining(t105); math.Abs(rem-3.0) > 0.1 {
		t.Fatalf("Remaining at t=10.5s = %v, want ~3.0", rem)
	}
}

func TestLeakyBucketPacingAndOverflow(t *testing.T) {
	t.Parallel()
	start := time.Date(2026, 3, 1, 0, 0, 0, 0, time.UTC)
	lb, err := NewLeakyBucket(2, 5, start)
	if err != nil {
		t.Fatalf("NewLeakyBucket failed: %v", err)
	}
	delay1, ok := lb.Offer(start, 2)
	if !ok || delay1 != 0 {
		t.Fatalf("first Offer = (%v, %v), want (0, true)", delay1, ok)
	}
	delay2, ok := lb.Offer(start, 2)
	if !ok || delay2 != time.Second {
		t.Fatalf("second Offer = (%v, %v), want (1s, true)", delay2, ok)
	}
	if _, ok := lb.Offer(start, 2); ok {
		t.Fatal("expected capacity overflow at level 4+2 > 5")
	}
	after := start.Add(1500 * time.Millisecond)
	if lvl := lb.PendingLevel(after); math.Abs(lvl-1.0) > 1e-6 {
		t.Fatalf("PendingLevel after 1.5s = %v, want 1.0", lvl)
	}
}

func TestQuotaManagerIdleEviction(t *testing.T) {
	t.Parallel()
	clk := NewManualClock(time.Date(2026, 3, 1, 0, 0, 0, 0, time.UTC))
	cfg := DefaultGlobalQuotaConfig()
	cfg.IdleBucketTTL = 5 * time.Minute
	qm := NewQuotaManager(cfg, clk)

	_ = qm.ConfigureTenant("t-idle", model.DefaultQuotaForTier(model.TierFree))
	_ = qm.ConfigureTenant("t-busy", model.DefaultQuotaForTier(model.TierFree))
	res, err := qm.Acquire("t-busy", model.PriorityNormal, 1)
	if err != nil {
		t.Fatalf("Acquire failed: %v", err)
	}

	clk.Advance(6 * time.Minute)
	evicted := qm.EvictIdle()
	if evicted != 1 {
		t.Fatalf("EvictIdle = %d, want 1 (only t-idle)", evicted)
	}
	if _, err := qm.Snapshot("t-idle"); !errors.Is(err, model.ErrNotFound) {
		t.Fatalf("expected t-idle to be evicted, got %v", err)
	}
	if !qm.Release(res) {
		t.Fatal("expected Release on t-busy reservation to return true")
	}
}

func TestQuotaManagerBurstBorrowAndConcurrencyGuards(t *testing.T) {
	t.Parallel()

	t.Run("concurrency_rejection_does_not_burn_tokens", func(t *testing.T) {
		clk := NewManualClock(time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC))
		qm := NewQuotaManager(DefaultGlobalQuotaConfig(), clk)
		err := qm.ConfigureTenant("t1", model.QuotaProfile{
			RatePerSec:       0,
			Burst:            10,
			MaxInFlight:      2,
			AllowBurstBorrow: false,
		})
		if err != nil {
			t.Fatalf("ConfigureTenant failed: %v", err)
		}

		res1, err := qm.Acquire("t1", model.PriorityNormal, 2)
		if err != nil {
			t.Fatalf("first Acquire failed: %v", err)
		}
		// Now InFlight == 2 (at MaxInFlight), AvailableTokens == 8.
		// Attempting another Acquire must fail due to concurrency limit WITHOUT burning rate tokens.
		if _, err := qm.Acquire("t1", model.PriorityNormal, 2); !errors.Is(err, model.ErrQuotaExceeded) {
			t.Fatalf("expected ErrQuotaExceeded at MaxInFlight, got %v", err)
		}
		snap, err := qm.Snapshot("t1")
		if err != nil {
			t.Fatalf("Snapshot failed: %v", err)
		}
		if math.Abs(snap.AvailableTokens-8.0) > 1e-6 {
			t.Fatalf("concurrency rejection burned tokens: available=%v, want 8.0", snap.AvailableTokens)
		}
		if !qm.Release(res1) {
			t.Fatal("expected first Release to succeed")
		}
	})

	t.Run("burst_borrow_deficit_cap_and_release_idempotent", func(t *testing.T) {
		clk := NewManualClock(time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC))
		cfg := DefaultGlobalQuotaConfig()
		cfg.BurstPoolRate = 0
		cfg.BurstPoolCapacity = 50
		qm := NewQuotaManager(cfg, clk)

		err := qm.ConfigureTenant("ent", model.QuotaProfile{
			RatePerSec:       0,
			Burst:            10,
			MaxInFlight:      20,
			AllowBurstBorrow: true,
			MaxBurstBorrow:   5,
		})
		if err != nil {
			t.Fatalf("ConfigureTenant failed: %v", err)
		}

		// Drain 7 tokens leaving 3 in tenant bucket.
		r1, err := qm.Acquire("ent", model.PriorityNormal, 7)
		if err != nil {
			t.Fatalf("initial Acquire failed: %v", err)
		}

		// Request 6 units at PriorityHigh: tenant has 3, deficit is 3 (<= MaxBurstBorrow=5).
		// Must drain tenant's 3 tokens and borrow ONLY 3 from global burst pool (leaving 47 in global pool).
		r2, err := qm.Acquire("ent", model.PriorityHigh, 6)
		if err != nil {
			t.Fatalf("burst borrow Acquire failed: %v", err)
		}
		if math.Abs(r2.TenantTokens-3.0) > 1e-6 || math.Abs(r2.BorrowedTokens-3.0) > 1e-6 {
			t.Fatalf("unexpected borrow split: tenant=%v borrowed=%v, want (3, 3)", r2.TenantTokens, r2.BorrowedTokens)
		}
		gs := qm.GlobalSnapshot()
		if math.Abs(gs.BurstPoolAvailable-47.0) > 1e-6 {
			t.Fatalf("global burst pool = %v, want 47.0", gs.BurstPoolAvailable)
		}

		// Request 6 units when tenant has 0: deficit is 6 > MaxBurstBorrow(5), must be rejected.
		if _, err := qm.Acquire("ent", model.PriorityCritical, 6); !errors.Is(err, model.ErrQuotaExceeded) {
			t.Fatalf("expected ErrQuotaExceeded when deficit exceeds MaxBurstBorrow, got %v", err)
		}

		// Idempotent Release: releasing r1 twice must only decrement once.
		if !qm.Release(r1) {
			t.Fatal("first Release(r1) should return true")
		}
		if qm.Release(r1) {
			t.Fatal("second Release(r1) should return false (idempotent)")
		}
		snap, _ := qm.Snapshot("ent")
		if snap.InFlight != 6 {
			t.Fatalf("InFlight after duplicate release = %d, want 6", snap.InFlight)
		}
		_ = qm.Release(r2)
	})
}
""",
    'internal/ratelimit/sliding_window.go': r"""package ratelimit

import (
	"fmt"
	"math"
	"sync"
	"time"
)

type windowSlot struct {
	bucketID int64
	count    float64
}

// SlidingWindowStats summarizes current sliding-window usage and decision counters.
type SlidingWindowStats struct {
	Window        time.Duration `json:"window"`
	Slots         int           `json:"slots"`
	Limit         float64       `json:"limit"`
	CurrentWeight float64       `json:"current_weight"`
	Remaining     float64       `json:"remaining"`
	Allowed       uint64        `json:"allowed"`
	Denied        uint64        `json:"denied"`
}

// SlidingWindowLimiter enforces a smoothed sliding-window rate limit using a sub-bucket ring buffer.
type SlidingWindowLimiter struct {
	mu           sync.Mutex
	window       time.Duration
	slotDuration time.Duration
	slots        []windowSlot
	limit        float64
	allowed      uint64
	denied       uint64
	lastSeen     time.Time
}

// NewSlidingWindowLimiter creates a sliding-window limiter split into slotCount sub-buckets.
func NewSlidingWindowLimiter(window time.Duration, slotCount int, limit float64) (*SlidingWindowLimiter, error) {
	if window <= 0 {
		return nil, fmt.Errorf("sliding window duration must be positive")
	}
	if slotCount < 2 || slotCount > 3600 {
		return nil, fmt.Errorf("slotCount must be between 2 and 3600")
	}
	if limit < 0 {
		return nil, fmt.Errorf("limit must be non-negative")
	}
	slotDur := window / time.Duration(slotCount)
	if slotDur <= 0 {
		return nil, fmt.Errorf("window too small for %d slots", slotCount)
	}
	return &SlidingWindowLimiter{
		window:       window,
		slotDuration: slotDur,
		slots:        make([]windowSlot, slotCount),
		limit:        limit,
	}, nil
}

func (s *SlidingWindowLimiter) normalizeNowLocked(now time.Time) time.Time {
	if !s.lastSeen.IsZero() && now.Before(s.lastSeen) {
		return s.lastSeen
	}
	s.lastSeen = now
	return now
}

func (s *SlidingWindowLimiter) bucketIndex(bucketID int64) int {
	n := int64(len(s.slots))
	idx := bucketID % n
	if idx < 0 {
		idx += n
	}
	return int(idx)
}

func (s *SlidingWindowLimiter) currentUsageLocked(now time.Time) float64 {
	slotNanos := s.slotDuration.Nanoseconds()
	nowNanos := now.UnixNano()
	currentBucket := nowNanos / slotNanos
	offsetInSlot := float64(nowNanos%slotNanos) / float64(slotNanos)
	if offsetInSlot < 0 {
		offsetInSlot += 1.0
	}

	oldestFullBucket := currentBucket - int64(len(s.slots)) + 1
	edgeBucket := currentBucket - int64(len(s.slots))
	var total float64

	for i := range s.slots {
		sl := s.slots[i]
		if sl.count == 0 {
			continue
		}
		if sl.bucketID >= oldestFullBucket && sl.bucketID <= currentBucket {
			total += sl.count
		} else if sl.bucketID == edgeBucket {
			weight := 1.0 - offsetInSlot
			if weight > 0 {
				total += sl.count * weight
			}
		}
	}
	return total
}

// Allow attempts to record an event of size weight within the sliding window.
func (s *SlidingWindowLimiter) Allow(now time.Time, weight float64) bool {
	if weight <= 0 {
		return true
	}
	s.mu.Lock()
	defer s.mu.Unlock()

	ts := s.normalizeNowLocked(now)
	used := s.currentUsageLocked(ts)
	if used+weight > s.limit+1e-9 {
		s.denied++
		return false
	}

	bucketID := ts.UnixNano() / s.slotDuration.Nanoseconds()
	idx := s.bucketIndex(bucketID)
	if s.slots[idx].bucketID != bucketID {
		s.slots[idx] = windowSlot{bucketID: bucketID, count: weight}
	} else {
		s.slots[idx].count += weight
	}
	s.allowed++
	return true
}

// CurrentUsage returns the interpolated weight currently occupying the window.
func (s *SlidingWindowLimiter) CurrentUsage(now time.Time) float64 {
	s.mu.Lock()
	defer s.mu.Unlock()
	ts := s.normalizeNowLocked(now)
	return s.currentUsageLocked(ts)
}

// Remaining returns the remaining budget before reaching the sliding window limit.
func (s *SlidingWindowLimiter) Remaining(now time.Time) float64 {
	s.mu.Lock()
	defer s.mu.Unlock()
	ts := s.normalizeNowLocked(now)
	rem := s.limit - s.currentUsageLocked(ts)
	if rem < 0 {
		return 0
	}
	return rem
}

// Reset clears all ring-buffer counters and decision statistics.
func (s *SlidingWindowLimiter) Reset(now time.Time) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range s.slots {
		s.slots[i] = windowSlot{}
	}
	s.allowed = 0
	s.denied = 0
	s.lastSeen = now
}

// Resize reconfigures window parameters while preserving limit validation.
func (s *SlidingWindowLimiter) Resize(window time.Duration, slotCount int, limit float64) error {
	if window <= 0 || slotCount < 2 || slotCount > 3600 || limit < 0 {
		return fmt.Errorf("invalid sliding window resize parameters")
	}
	slotDur := window / time.Duration(slotCount)
	if slotDur <= 0 {
		return fmt.Errorf("window too small for %d slots", slotCount)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.window = window
	s.slotDuration = slotDur
	s.slots = make([]windowSlot, slotCount)
	s.limit = limit
	return nil
}

// Stats returns a point-in-time summary of the sliding-window limiter.
func (s *SlidingWindowLimiter) Stats(now time.Time) SlidingWindowStats {
	s.mu.Lock()
	defer s.mu.Unlock()
	ts := s.normalizeNowLocked(now)
	used := s.currentUsageLocked(ts)
	return SlidingWindowStats{
		Window:        s.window,
		Slots:         len(s.slots),
		Limit:         s.limit,
		CurrentWeight: used,
		Remaining:     math.Max(0, s.limit-used),
		Allowed:       s.allowed,
		Denied:        s.denied,
	}
}
""",
    'internal/ratelimit/token_bucket.go': r"""package ratelimit

import (
	"math"
	"sync"
	"time"
)

// Clock supplies timestamps to rate limiters and schedulers for deterministic testing.
type Clock interface {
	Now() time.Time
}

// RealClock delegates directly to the system wall clock.
type RealClock struct{}

// Now returns time.Now().UTC().
func (RealClock) Now() time.Time {
	return time.Now().UTC()
}

// ManualClock is a thread-safe controllable clock for deterministic unit and concurrency tests.
type ManualClock struct {
	mu  sync.RWMutex
	now time.Time
}

// NewManualClock initializes a ManualClock anchored at start.
func NewManualClock(start time.Time) *ManualClock {
	return &ManualClock{now: start.UTC()}
}

// Now returns the current simulated timestamp.
func (c *ManualClock) Now() time.Time {
	c.mu.RLock()
	defer c.mu.RUnlock()
	return c.now
}

// Advance moves the simulated clock forward by d.
func (c *ManualClock) Advance(d time.Duration) time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.now = c.now.Add(d)
	return c.now
}

// Set replaces the simulated timestamp explicitly.
func (c *ManualClock) Set(t time.Time) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.now = t.UTC()
}

// TokenBucketSnapshot captures a point-in-time view of a TokenBucket.
type TokenBucketSnapshot struct {
	Rate       float64   `json:"rate"`
	Capacity   float64   `json:"capacity"`
	Tokens     float64   `json:"tokens"`
	LastRefill time.Time `json:"last_refill"`
	Allowed    uint64    `json:"allowed"`
	Denied     uint64    `json:"denied"`
}

// TokenBucket implements a thread-safe continuous-refill token bucket limiter.
type TokenBucket struct {
	mu         sync.Mutex
	rate       float64
	capacity   float64
	tokens     float64
	lastRefill time.Time
	allowed    uint64
	denied     uint64
}

// NewTokenBucket creates a full TokenBucket with the specified refill rate (tokens/sec) and burst capacity.
func NewTokenBucket(rate, capacity float64, start time.Time) *TokenBucket {
	if rate < 0 {
		rate = 0
	}
	if capacity < 0 {
		capacity = 0
	}
	return &TokenBucket{
		rate:       rate,
		capacity:   capacity,
		tokens:     capacity,
		lastRefill: start,
	}
}

func (b *TokenBucket) refillLocked(now time.Time) {
	if b.lastRefill.IsZero() {
		b.lastRefill = now
		return
	}
	if now.After(b.lastRefill) {
		elapsed := now.Sub(b.lastRefill).Seconds()
		b.tokens = math.Min(b.capacity, b.tokens+elapsed*b.rate)
		b.lastRefill = now
	}
}

// Allow attempts to consume a single token at timestamp now.
func (b *TokenBucket) Allow(now time.Time) bool {
	return b.AllowN(now, 1.0)
}

// AllowN attempts to consume n tokens atomically at timestamp now.
func (b *TokenBucket) AllowN(now time.Time, n float64) bool {
	if n <= 0 {
		return true
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.refillLocked(now)
	if b.tokens+1e-9 >= n {
		b.tokens = math.Max(0, b.tokens-n)
		b.allowed++
		return true
	}
	b.denied++
	return false
}

// Available returns the current refilled token count without consuming tokens.
func (b *TokenBucket) Available(now time.Time) float64 {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.refillLocked(now)
	return b.tokens
}

// DrainUpTo consumes up to maxTokens from the bucket and returns the exact amount consumed.
func (b *TokenBucket) DrainUpTo(now time.Time, maxTokens float64) float64 {
	if maxTokens <= 0 {
		return 0
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.refillLocked(now)
	take := math.Min(b.tokens, maxTokens)
	if take < 0 {
		take = 0
	}
	b.tokens = math.Max(0, b.tokens-take)
	if take > 0 {
		b.allowed++
	}
	return take
}

// ReturnTokens credits tokens back into the bucket, capped at capacity.
func (b *TokenBucket) ReturnTokens(now time.Time, n float64) {
	if n <= 0 {
		return
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.refillLocked(now)
	b.tokens = math.Min(b.capacity, b.tokens+n)
}

// ReserveDuration estimates how long a caller must wait until n tokens become available.
// It returns (0, true) if immediately satisfiable, or (0, false) if unsatisfiable.
func (b *TokenBucket) ReserveDuration(now time.Time, n float64) (time.Duration, bool) {
	if n <= 0 {
		return 0, true
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.refillLocked(now)
	if n > b.capacity {
		return 0, false
	}
	if b.tokens+1e-9 >= n {
		return 0, true
	}
	if b.rate <= 0 {
		return 0, false
	}
	deficit := n - b.tokens
	secs := deficit / b.rate
	return time.Duration(math.Ceil(secs * float64(time.Second))), true
}

// SetRate dynamically updates the bucket's refill rate and capacity while clamping stored tokens.
func (b *TokenBucket) SetRate(now time.Time, rate, capacity float64) {
	if rate < 0 {
		rate = 0
	}
	if capacity < 0 {
		capacity = 0
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	b.refillLocked(now)
	b.rate = rate
	b.capacity = capacity
	if b.tokens > capacity {
		b.tokens = capacity
	}
}

// Snapshot returns a consistent diagnostic view of the bucket at timestamp now.
func (b *TokenBucket) Snapshot(now time.Time) TokenBucketSnapshot {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.refillLocked(now)
	return TokenBucketSnapshot{
		Rate:       b.rate,
		Capacity:   b.capacity,
		Tokens:     b.tokens,
		LastRefill: b.lastRefill,
		Allowed:    b.allowed,
		Denied:     b.denied,
	}
}
""",
    'internal/scheduler/backoff.go': r"""package scheduler

import (
	"hash/fnv"
	"math"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

// BackoffCalculator computes deterministic jittered retry delays from a model.RetryPolicy.
type BackoffCalculator struct{}

// ComputeDelay calculates the retry delay for the given 1-based attempt number.
// Uses deterministic FNV + xorshift64 jitter keyed on (jobID, attempt) for reproducible scheduling.
func (BackoffCalculator) ComputeDelay(policy model.RetryPolicy, jobID model.JobID, attempt int) time.Duration {
	if attempt < 1 {
		attempt = 1
	}
	if policy.InitialBackoff <= 0 {
		return 0
	}
	mult := policy.Multiplier
	if mult < 1.0 {
		mult = 1.0
	}

	raw := float64(policy.InitialBackoff) * math.Pow(mult, float64(attempt-1))
	maxFloat := float64(policy.MaxBackoff)
	if maxFloat > 0 && raw > maxFloat {
		raw = maxFloat
	}

	if policy.JitterRatio > 0 {
		unit := deterministicUnitFloat(string(jobID), uint64(attempt))
		// Map unit [0, 1) symmetrically into [-JitterRatio, +JitterRatio].
		factor := 1.0 + (unit*2.0-1.0)*policy.JitterRatio
		raw *= factor
		if raw < 0 {
			raw = 0
		}
		if maxFloat > 0 && raw > maxFloat {
			raw = maxFloat
		}
	}

	return time.Duration(math.Round(raw))
}

// ShouldRetry reports whether a job with the given attempt count can be retried under policy.
func (BackoffCalculator) ShouldRetry(policy model.RetryPolicy, currentAttempt int) bool {
	if policy.MaxAttempts < 1 {
		return false
	}
	return currentAttempt < policy.MaxAttempts
}

func deterministicUnitFloat(seedKey string, attempt uint64) float64 {
	h := fnv.New64a()
	_, _ = h.Write([]byte(seedKey))
	state := h.Sum64() ^ (attempt * 0x9E3779B97F4A7C15)
	if state == 0 {
		state = 0x517CC1B727220A95
	}
	// xorshift64*
	state ^= state >> 12
	state ^= state << 25
	state ^= state >> 27
	val := state * 0x2545F4914F6CDD1D
	return float64(val>>11) / float64(uint64(1)<<53)
}

type retryWindowEvent struct {
	at      time.Time
	isRetry bool
}

// RetryBudget prevents cascading retry storms by capping retries as a fraction of recent traffic.
type RetryBudget struct {
	mu            sync.Mutex
	window        time.Duration
	maxRetryRatio float64
	minRetries    int
	events        []retryWindowEvent
	totalAllowed  uint64
	totalDenied   uint64
}

// NewRetryBudget creates a RetryBudget allowing up to maxRetryRatio of traffic over window
// (plus at least minRetries per window regardless of low volume).
func NewRetryBudget(window time.Duration, maxRetryRatio float64, minRetries int) *RetryBudget {
	if window <= 0 {
		window = time.Minute
	}
	if maxRetryRatio <= 0 || maxRetryRatio > 1.0 {
		maxRetryRatio = 0.25
	}
	if minRetries < 0 {
		minRetries = 0
	}
	return &RetryBudget{
		window:        window,
		maxRetryRatio: maxRetryRatio,
		minRetries:    minRetries,
	}
}

func (b *RetryBudget) pruneLocked(now time.Time) {
	cutoff := now.Add(-b.window)
	keep := 0
	for keep < len(b.events) && b.events[keep].at.Before(cutoff) {
		keep++
	}
	if keep > 0 {
		b.events = append(b.events[:0], b.events[keep:]...)
	}
}

// RecordPrimaryAttempt records an original (non-retry) dispatch attempt.
func (b *RetryBudget) RecordPrimaryAttempt(now time.Time) {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	b.events = append(b.events, retryWindowEvent{at: now, isRetry: false})
}

// AllowRetry determines whether a retry attempt fits within the current retry-storm budget.
func (b *RetryBudget) AllowRetry(now time.Time) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)

	primaries := 0
	retries := 0
	for _, ev := range b.events {
		if ev.isRetry {
			retries++
		} else {
			primaries++
		}
	}

	allowedByRatio := int(math.Floor(float64(primaries) * b.maxRetryRatio))
	limit := allowedByRatio
	if b.minRetries > limit {
		limit = b.minRetries
	}
	if retries >= limit {
		b.totalDenied++
		return false
	}

	b.events = append(b.events, retryWindowEvent{at: now, isRetry: true})
	b.totalAllowed++
	return true
}

// Stats returns (retriesInWindow, primariesInWindow, totalAllowed, totalDenied).
func (b *RetryBudget) Stats(now time.Time) (retries, primaries int, allowed, denied uint64) {
	b.mu.Lock()
	defer b.mu.Unlock()
	b.pruneLocked(now)
	for _, ev := range b.events {
		if ev.isRetry {
			retries++
		} else {
			primaries++
		}
	}
	return retries, primaries, b.totalAllowed, b.totalDenied
}
""",
    'internal/scheduler/engine.go': r"""package scheduler

import (
	"context"
	"encoding/json"
	"fmt"
	"sort"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/health"
	"github.com/chronoflow/engine/internal/metrics"
	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
	"github.com/chronoflow/engine/internal/wal"
)

// OrchestratorConfig defines runtime configuration for the multi-tenant Orchestrator.
type OrchestratorConfig struct {
	MaxQueueCapacity  int
	AgingInterval     time.Duration
	DefaultLeaseTTL   time.Duration
	RetryBudgetWindow time.Duration
	MaxRetryRatio     float64
	MinRetriesPerWin  int
}

// DefaultOrchestratorConfig returns production defaults for OrchestratorConfig.
func DefaultOrchestratorConfig() OrchestratorConfig {
	return OrchestratorConfig{
		MaxQueueCapacity:  10000,
		AgingInterval:     30 * time.Second,
		DefaultLeaseTTL:   30 * time.Second,
		RetryBudgetWindow: time.Minute,
		MaxRetryRatio:     0.5,
		MinRetriesPerWin:  10,
	}
}

// OrchestratorStats aggregates high-level runtime metrics across orchestrator subsystems.
type OrchestratorStats struct {
	TotalJobs   int                           `json:"total_jobs"`
	JobsByState map[model.JobState]int        `json:"jobs_by_state"`
	Queue       QueueStats                    `json:"queue"`
	Leases      LeaseStats                    `json:"leases"`
	Quota       ratelimit.GlobalUsageSnapshot `json:"quota"`
	LastWALLSN  uint64                        `json:"last_wal_lsn"`
}

// Orchestrator coordinates job intake, quota accounting, durable WAL logging, fair-share queueing,
// fenced lease dispatching, retries, cancellation, and crash recovery.
type Orchestrator struct {
	mu           sync.Mutex
	cfg          OrchestratorConfig
	clock        ratelimit.Clock
	tenants      *model.TenantRegistry
	quota        *ratelimit.QuotaManager
	wal          *wal.WAL
	leases       *LeaseManager
	queue        *FairPriorityQueue
	workers      *WorkerRegistry
	backoff      BackoffCalculator
	retryBudget  *RetryBudget
	metrics      *metrics.Registry
	health       *health.Monitor
	jobs         map[model.JobID]*model.JobRecord
	reservations map[model.JobID]ratelimit.Reservation
}

// NewOrchestrator wires all subsystems into a ready-to-run Orchestrator instance.
func NewOrchestrator(
	cfg OrchestratorConfig,
	clock ratelimit.Clock,
	tenants *model.TenantRegistry,
	quota *ratelimit.QuotaManager,
	eventLog *wal.WAL,
	reg *metrics.Registry,
	mon *health.Monitor,
) *Orchestrator {
	if clock == nil {
		clock = ratelimit.RealClock{}
	}
	if cfg.MaxQueueCapacity <= 0 {
		cfg.MaxQueueCapacity = DefaultOrchestratorConfig().MaxQueueCapacity
	}
	if cfg.DefaultLeaseTTL <= 0 {
		cfg.DefaultLeaseTTL = DefaultOrchestratorConfig().DefaultLeaseTTL
	}
	if tenants == nil {
		tenants = model.NewTenantRegistry(clock.Now)
	}
	if quota == nil {
		quota = ratelimit.NewQuotaManager(ratelimit.DefaultGlobalQuotaConfig(), clock)
	}
	if reg == nil {
		reg = metrics.NewRegistry(2000)
	}
	if mon == nil {
		mon = health.NewMonitor(clock)
	}

	o := &Orchestrator{
		cfg:          cfg,
		clock:        clock,
		tenants:      tenants,
		quota:        quota,
		wal:          eventLog,
		leases:       NewLeaseManager(clock),
		queue:        NewFairPriorityQueue(cfg.MaxQueueCapacity, cfg.AgingInterval),
		workers:      NewWorkerRegistry(clock),
		retryBudget:  NewRetryBudget(cfg.RetryBudgetWindow, cfg.MaxRetryRatio, cfg.MinRetriesPerWin),
		metrics:      reg,
		health:       mon,
		jobs:         make(map[model.JobID]*model.JobRecord),
		reservations: make(map[model.JobID]ratelimit.Reservation),
	}

	_ = o.health.Register(health.ProbeRegistration{
		Name:              "wal",
		Critical:          true,
		Timeout:           time.Second,
		FailureThreshold:  2,
		RecoveryThreshold: 1,
		Check: func(_ context.Context) error {
			if o.wal == nil {
				return nil
			}
			return o.wal.Sync()
		},
	})
	return o
}

// RegisterTenant registers a tenant in both the TenantRegistry and QuotaManager, and sets its queue cap.
func (o *Orchestrator) RegisterTenant(cfg model.TenantConfig) error {
	if err := o.tenants.Upsert(cfg); err != nil {
		return err
	}
	if err := o.quota.ConfigureTenant(cfg.ID, cfg.Quota); err != nil {
		return err
	}
	if cfg.Quota.MaxQueueDepth > 0 {
		o.queue.SetTenantLimit(cfg.ID, cfg.Quota.MaxQueueDepth)
	}
	return nil
}

// RegisterWorker registers or updates an execution worker in the WorkerRegistry.
func (o *Orchestrator) RegisterWorker(info WorkerInfo) error {
	return o.workers.Register(info)
}

// Workers returns the orchestrator's WorkerRegistry.
func (o *Orchestrator) Workers() *WorkerRegistry {
	return o.workers
}

// Leases returns the orchestrator's LeaseManager.
func (o *Orchestrator) Leases() *LeaseManager {
	return o.leases
}

// Quota returns the orchestrator's QuotaManager.
func (o *Orchestrator) Quota() *ratelimit.QuotaManager {
	return o.quota
}

// Metrics returns the orchestrator's metrics Registry.
func (o *Orchestrator) Metrics() *metrics.Registry {
	return o.metrics
}

// Health returns the orchestrator's health Monitor.
func (o *Orchestrator) Health() *health.Monitor {
	return o.health
}

// SubmitJob validates, enforces tenant quotas, logs to WAL, and enqueues a new job.
func (o *Orchestrator) SubmitJob(ctx context.Context, spec model.JobSpec) (*model.JobRecord, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	spec.Normalize()
	if err := spec.Validate(); err != nil {
		return nil, err
	}

	tenantCfg, err := o.tenants.Get(spec.TenantID)
	if err != nil {
		return nil, err
	}
	if tenantCfg.Disabled {
		return nil, model.WrapError(model.CodeTenantDisabled, model.ErrTenantDisabled, fmt.Sprintf("tenant %s is disabled", spec.TenantID))
	}

	res, err := o.quota.Acquire(spec.TenantID, spec.Priority, spec.CostUnits)
	if err != nil {
		o.metrics.IncCounter("chronoflow_quota_rejected_total", metrics.Labels{"tenant_id": string(spec.TenantID)})
		return nil, err
	}
	_ = res

	o.mu.Lock()
	defer o.mu.Unlock()

	if _, exists := o.jobs[spec.ID]; exists {
		return nil, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("job %s already exists", spec.ID))
	}

	now := o.clock.Now()
	if o.wal != nil {
		payload, err := model.EncodeJobSpecJSON(spec)
		if err != nil {
			return nil, err
		}
		if _, err := o.wal.Append(wal.Record{
			Op:        wal.OpJobSubmitted,
			Timestamp: now.UnixNano(),
			JobID:     spec.ID,
			TenantID:  spec.TenantID,
			Payload:   payload,
		}); err != nil {
			return nil, err
		}
	}

	qItem := QueuedItem{
		JobID:        spec.ID,
		TenantID:     spec.TenantID,
		Priority:     spec.Priority,
		TenantWeight: tenantCfg.Tier.FairShareWeight(),
		EnqueuedAt:   now,
		CostUnits:    spec.CostUnits,
	}
	if err := o.queue.Push(qItem); err != nil {
		return nil, err
	}

	rec := &model.JobRecord{
		Spec:        spec.Clone(),
		State:       model.JobStatePending,
		CreatedAt:   now,
		UpdatedAt:   now,
		ScheduledAt: now,
	}
	_ = rec.RecordTransition(model.JobStateQueued, now, "submitted", 0)
	o.jobs[spec.ID] = rec

	o.metrics.IncCounter("chronoflow_jobs_submitted_total", metrics.Labels{
		"tenant_id": string(spec.TenantID),
		"priority":  spec.Priority.String(),
	})
	o.metrics.SetGauge("chronoflow_queue_depth", nil, float64(o.queue.Len()))
	return rec.Clone(), nil
}

// DispatchNext dequeues the next ready job and issues a fenced lease to workerID.
func (o *Orchestrator) DispatchNext(ctx context.Context, workerID string, leaseTTL time.Duration) (*model.JobRecord, *model.LeaseInfo, error) {
	if err := ctx.Err(); err != nil {
		return nil, nil, err
	}
	if workerID == "" {
		return nil, nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "worker_id is required")
	}
	if leaseTTL <= 0 {
		leaseTTL = o.cfg.DefaultLeaseTTL
	}

	if err := o.workers.AcquireSlot(workerID); err != nil {
		return nil, nil, err
	}

	o.mu.Lock()
	defer o.mu.Unlock()

	now := o.clock.Now()
	item, ok := o.queue.PopReady(now)
	if !ok {
		o.workers.ReleaseSlot(workerID)
		return nil, nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, "no ready jobs available for dispatch")
	}

	job, exists := o.jobs[item.JobID]
	if !exists || job.State.IsTerminal() {
		o.workers.ReleaseSlot(workerID)
		return nil, nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("queued job %s is no longer dispatchable", item.JobID))
	}

	nextAttempt := job.Attempt + 1
	lease, err := o.leases.Acquire(job.Spec.ID, workerID, nextAttempt, leaseTTL)
	if err != nil {
		_ = o.queue.Push(item)
		o.workers.ReleaseSlot(workerID)
		return nil, nil, err
	}

	if o.wal != nil {
		leaseJSON, _ := json.Marshal(lease)
		if _, err := o.wal.Append(wal.Record{
			Op:         wal.OpLeaseAcquired,
			Timestamp:  now.UnixNano(),
			JobID:      job.Spec.ID,
			TenantID:   job.Spec.TenantID,
			FenceToken: lease.FenceToken,
			Payload:    leaseJSON,
		}); err != nil {
			_, _ = o.leases.Revoke(job.Spec.ID)
			_ = o.queue.Push(item)
			o.workers.ReleaseSlot(workerID)
			return nil, nil, err
		}
	}

	job.Attempt = nextAttempt
	job.ActiveLease = lease.Clone()
	if err := job.RecordTransition(model.JobStateLeased, now, fmt.Sprintf("leased to %s", workerID), lease.FenceToken); err != nil {
		_, _ = o.leases.Revoke(job.Spec.ID)
		o.workers.ReleaseSlot(workerID)
		return nil, nil, err
	}
	if nextAttempt == 1 {
		o.retryBudget.RecordPrimaryAttempt(now)
	}

	o.metrics.IncCounter("chronoflow_jobs_dispatched_total", metrics.Labels{"tenant_id": string(job.Spec.TenantID)})
	o.metrics.SetGauge("chronoflow_queue_depth", nil, float64(o.queue.Len()))
	return job.Clone(), lease.Clone(), nil
}

// RenewLease extends the lease TTL for an active leased job after verifying fencing credentials.
func (o *Orchestrator) RenewLease(ctx context.Context, req model.RenewLeaseRequest) (*model.LeaseInfo, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if err := req.Validate(); err != nil {
		return nil, err
	}

	o.mu.Lock()
	defer o.mu.Unlock()

	lease, err := o.leases.Renew(req.JobID, req.WorkerID, req.FenceToken, req.TTL)
	if err != nil {
		return nil, err
	}
	if job, ok := o.jobs[req.JobID]; ok {
		job.ActiveLease = lease
		job.UpdatedAt = o.clock.Now()
	}
	return lease, nil
}

// CompleteJob records the outcome of a leased job attempt, validating fencing token and ownership.
func (o *Orchestrator) CompleteJob(ctx context.Context, req model.CompletionRequest) (*model.JobRecord, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if err := req.Validate(); err != nil {
		return nil, err
	}

	o.mu.Lock()
	defer o.mu.Unlock()

	job, ok := o.jobs[req.JobID]
	if !ok {
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("job %s not found", req.JobID))
	}

	lease, err := o.leases.ValidateAndRelease(req.JobID, req.WorkerID, req.FenceToken)
	if err != nil {
		return nil, err
	}
	o.workers.ReleaseSlot(lease.WorkerID)

	now := o.clock.Now()
	job.ActiveLease = nil
	if req.FenceToken > job.LastFenceToken {
		job.LastFenceToken = req.FenceToken
	}

	if req.Succeeded {
		if req.Output != nil {
			job.Output = make(map[string]string, len(req.Output))
			for k, v := range req.Output {
				job.Output[k] = v
			}
		}
		if o.wal != nil {
			payload, _ := model.EncodeCompletionPayload(model.CompletionPayload{
				WorkerID:   req.WorkerID,
				FenceToken: lease.FenceToken,
				Attempt:    job.Attempt,
				Output:     job.Output,
			})
			if _, err := o.wal.Append(wal.Record{
				Op:         wal.OpJobCompleted,
				Timestamp:  now.UnixNano(),
				JobID:      job.Spec.ID,
				TenantID:   job.Spec.TenantID,
				FenceToken: lease.FenceToken,
				Payload:    payload,
			}); err != nil {
				return nil, err
			}
		}
		_ = job.RecordTransition(model.JobStateSucceeded, now, "completed", lease.FenceToken)
		o.metrics.IncCounter("chronoflow_jobs_succeeded_total", metrics.Labels{"tenant_id": string(job.Spec.TenantID)})
		return job.Clone(), nil
	}

	job.LastError = req.ErrorMsg
	canRetry := o.backoff.ShouldRetry(job.Spec.RetryPolicy, job.Attempt) && o.retryBudget.AllowRetry(now)
	if canRetry {
		delay := o.backoff.ComputeDelay(job.Spec.RetryPolicy, job.Spec.ID, job.Attempt)
		nextRun := now.Add(delay)
		if o.wal != nil {
			payload, _ := model.EncodeCompletionPayload(model.CompletionPayload{
				WorkerID:   req.WorkerID,
				FenceToken: lease.FenceToken,
				Attempt:    job.Attempt,
				ErrorMsg:   req.ErrorMsg,
				NextRunAt:  &nextRun,
			})
			if _, err := o.wal.Append(wal.Record{
				Op:         wal.OpJobFailed,
				Timestamp:  now.UnixNano(),
				JobID:      job.Spec.ID,
				TenantID:   job.Spec.TenantID,
				FenceToken: lease.FenceToken,
				Payload:    payload,
			}); err != nil {
				return nil, err
			}
		}
		_ = job.RecordTransition(model.JobStateFailed, now, req.ErrorMsg, lease.FenceToken)
		_ = job.RecordTransition(model.JobStateQueued, now, "retry scheduled", lease.FenceToken)
		job.ScheduledAt = nextRun

		weight := 1
		if tCfg, err := o.tenants.Get(job.Spec.TenantID); err == nil {
			weight = tCfg.Tier.FairShareWeight()
		}
		_ = o.queue.Push(QueuedItem{
			JobID:        job.Spec.ID,
			TenantID:     job.Spec.TenantID,
			Priority:     job.Spec.Priority,
			TenantWeight: weight,
			EnqueuedAt:   now,
			NotBefore:    nextRun,
			CostUnits:    job.Spec.CostUnits,
		})
		o.metrics.IncCounter("chronoflow_jobs_retried_total", metrics.Labels{"tenant_id": string(job.Spec.TenantID)})
		return job.Clone(), nil
	}

	if o.wal != nil {
		payload, _ := model.EncodeCompletionPayload(model.CompletionPayload{
			WorkerID:   req.WorkerID,
			FenceToken: lease.FenceToken,
			Attempt:    job.Attempt,
			ErrorMsg:   req.ErrorMsg,
		})
		if _, err := o.wal.Append(wal.Record{
			Op:         wal.OpJobDeadLettered,
			Timestamp:  now.UnixNano(),
			JobID:      job.Spec.ID,
			TenantID:   job.Spec.TenantID,
			FenceToken: lease.FenceToken,
			Payload:    payload,
		}); err != nil {
			return nil, err
		}
	}
	_ = job.RecordTransition(model.JobStateDeadLettered, now, req.ErrorMsg, lease.FenceToken)
	o.metrics.IncCounter("chronoflow_jobs_dead_lettered_total", metrics.Labels{"tenant_id": string(job.Spec.TenantID)})
	return job.Clone(), nil
}

// CancelJob transitions a non-terminal job to Cancelled, revoking any active lease and removing it from queue.
func (o *Orchestrator) CancelJob(ctx context.Context, jobID model.JobID, reason string) (*model.JobRecord, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if jobID == "" {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "job_id is required")
	}

	o.mu.Lock()
	defer o.mu.Unlock()

	job, ok := o.jobs[jobID]
	if !ok {
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("job %s not found", jobID))
	}
	if job.State.IsTerminal() {
		return nil, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("job %s is already in terminal state %s", jobID, job.State))
	}

	now := o.clock.Now()
	if lease, revoked := o.leases.Revoke(jobID); revoked {
		o.workers.ReleaseSlot(lease.WorkerID)
	}
	o.queue.Remove(jobID)
	job.ActiveLease = nil

	if o.wal != nil {
		if _, err := o.wal.Append(wal.Record{
			Op:        wal.OpJobCancelled,
			Timestamp: now.UnixNano(),
			JobID:     job.Spec.ID,
			TenantID:  job.Spec.TenantID,
			Payload:   []byte(reason),
		}); err != nil {
			return nil, err
		}
	}

	if reason == "" {
		reason = "cancelled by operator"
	}
	_ = job.RecordTransition(model.JobStateCancelled, now, reason, 0)
	o.metrics.IncCounter("chronoflow_jobs_cancelled_total", metrics.Labels{"tenant_id": string(job.Spec.TenantID)})
	return job.Clone(), nil
}

// SweepExpiredLeases expires stale worker leases and either re-enqueues or dead-letters affected jobs.
func (o *Orchestrator) SweepExpiredLeases(ctx context.Context) (int, error) {
	if err := ctx.Err(); err != nil {
		return 0, err
	}

	o.mu.Lock()
	defer o.mu.Unlock()

	expired := o.leases.SweepExpired()
	if len(expired) == 0 {
		return 0, nil
	}

	now := o.clock.Now()
	for _, lease := range expired {
		o.workers.ReleaseSlot(lease.WorkerID)
		job, ok := o.jobs[lease.JobID]
		if !ok || job.State.IsTerminal() {
			continue
		}
		job.ActiveLease = nil

		if o.backoff.ShouldRetry(job.Spec.RetryPolicy, job.Attempt) {
			_ = job.RecordTransition(model.JobStateQueued, now, "lease expired; re-queued", lease.FenceToken)
			job.ScheduledAt = now
			weight := 1
			if tCfg, err := o.tenants.Get(job.Spec.TenantID); err == nil {
				weight = tCfg.Tier.FairShareWeight()
			}
			_ = o.queue.Push(QueuedItem{
				JobID:        job.Spec.ID,
				TenantID:     job.Spec.TenantID,
				Priority:     job.Spec.Priority,
				TenantWeight: weight,
				EnqueuedAt:   now,
				CostUnits:    job.Spec.CostUnits,
			})
		} else {
			if o.wal != nil {
				_, _ = o.wal.Append(wal.Record{
					Op:         wal.OpJobDeadLettered,
					Timestamp:  now.UnixNano(),
					JobID:      job.Spec.ID,
					TenantID:   job.Spec.TenantID,
					FenceToken: lease.FenceToken,
					Payload:    []byte("lease expired and retries exhausted"),
				})
			}
			_ = job.RecordTransition(model.JobStateDeadLettered, now, "lease expired; retries exhausted", lease.FenceToken)
		}
	}
	return len(expired), nil
}

// Recover replays the WAL into in-memory state, restores queued work, and re-establishes fencing continuity.
func (o *Orchestrator) Recover(ctx context.Context) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if o.wal == nil {
		return nil
	}

	o.mu.Lock()
	defer o.mu.Unlock()

	err := o.wal.Replay(0, func(rec wal.Record) error {
		return o.applyWALRecordLocked(rec)
	})
	if err != nil {
		return err
	}

	// Re-enqueue any non-terminal jobs that survived recovery without an active worker lease.
	now := o.clock.Now()
	jobIDs := make([]model.JobID, 0, len(o.jobs))
	for id := range o.jobs {
		jobIDs = append(jobIDs, id)
	}
	sort.Slice(jobIDs, func(i, j int) bool {
		return jobIDs[i] < jobIDs[j]
	})
	for _, id := range jobIDs {
		job := o.jobs[id]
		if job.State.IsTerminal() {
			continue
		}
		if job.State == model.JobStateLeased || job.State == model.JobStateRunning {
			job.ActiveLease = nil
			_ = job.RecordTransition(model.JobStateQueued, now, "recovered after restart", job.LastFenceToken)
		}
		if !o.queue.Contains(job.Spec.ID) {
			weight := 1
			if tCfg, err := o.tenants.Get(job.Spec.TenantID); err == nil {
				weight = tCfg.Tier.FairShareWeight()
			}
			_ = o.queue.Push(QueuedItem{
				JobID:        job.Spec.ID,
				TenantID:     job.Spec.TenantID,
				Priority:     job.Spec.Priority,
				TenantWeight: weight,
				EnqueuedAt:   job.CreatedAt,
				NotBefore:    job.ScheduledAt,
				CostUnits:    job.Spec.CostUnits,
			})
		}
	}
	return nil
}

func (o *Orchestrator) applyWALRecordLocked(rec wal.Record) error {
	ts := time.Unix(0, rec.Timestamp).UTC()
	if rec.Timestamp == 0 {
		ts = o.clock.Now()
	}

	switch rec.Op {
	case wal.OpSnapshotCheckpoint:
		snap, err := wal.DecodeCheckpointSnapshot(rec.Payload)
		if err != nil {
			return err
		}
		for _, cj := range snap.Jobs {
			spec := model.JobSpec{
				ID:          cj.JobID,
				TenantID:    cj.TenantID,
				Priority:    model.PriorityNormal,
				CostUnits:   1,
				RetryPolicy: model.DefaultRetryPolicy(),
			}
			if len(cj.SpecPayload) > 0 {
				if decoded, err := model.DecodeJobSpecJSON(cj.SpecPayload); err == nil {
					spec = decoded
				}
			}
			spec.Normalize()
			state := opToRecoveredState(cj.LastOp)
			o.jobs[cj.JobID] = &model.JobRecord{
				Spec:           spec,
				State:          state,
				LastFenceToken: cj.MaxFenceToken,
				CreatedAt:      ts,
				UpdatedAt:      ts,
				ScheduledAt:    ts,
			}
		}
		return nil

	case wal.OpJobSubmitted:
		spec, err := model.DecodeJobSpecJSON(rec.Payload)
		if err != nil {
			return err
		}
		spec.Normalize()
		o.jobs[spec.ID] = &model.JobRecord{
			Spec:        spec,
			State:       model.JobStateQueued,
			CreatedAt:   ts,
			UpdatedAt:   ts,
			ScheduledAt: ts,
		}
		return nil

	case wal.OpLeaseAcquired:
		job, ok := o.jobs[rec.JobID]
		if !ok {
			return nil
		}
		var lease model.LeaseInfo
		if len(rec.Payload) > 0 {
			_ = json.Unmarshal(rec.Payload, &lease)
		}
		if lease.Attempt > job.Attempt {
			job.Attempt = lease.Attempt
		} else {
			job.Attempt++
		}
		if rec.FenceToken > job.LastFenceToken {
			job.LastFenceToken = rec.FenceToken
		}
		job.State = model.JobStateLeased
		job.UpdatedAt = ts
		return nil

	case wal.OpJobCompleted:
		job, ok := o.jobs[rec.JobID]
		if !ok {
			return nil
		}
		if len(rec.Payload) > 0 {
			if cp, err := model.DecodeCompletionPayload(rec.Payload); err == nil {
				job.Output = cp.Output
			}
		}
		if rec.FenceToken > job.LastFenceToken {
			job.LastFenceToken = rec.FenceToken
		}
		job.State = model.JobStateSucceeded
		job.ActiveLease = nil
		job.UpdatedAt = ts
		job.CompletedAt = &ts
		return nil

	case wal.OpJobFailed:
		job, ok := o.jobs[rec.JobID]
		if !ok {
			return nil
		}
		if len(rec.Payload) > 0 {
			if cp, err := model.DecodeCompletionPayload(rec.Payload); err == nil {
				job.LastError = cp.ErrorMsg
				if cp.NextRunAt != nil {
					job.ScheduledAt = *cp.NextRunAt
				}
			}
		}
		if rec.FenceToken > job.LastFenceToken {
			job.LastFenceToken = rec.FenceToken
		}
		job.State = model.JobStateQueued
		job.ActiveLease = nil
		job.UpdatedAt = ts
		return nil

	case wal.OpJobCancelled:
		job, ok := o.jobs[rec.JobID]
		if !ok {
			return nil
		}
		job.State = model.JobStateCancelled
		job.ActiveLease = nil
		job.UpdatedAt = ts
		job.CompletedAt = &ts
		return nil

	case wal.OpJobDeadLettered:
		job, ok := o.jobs[rec.JobID]
		if !ok {
			return nil
		}
		if rec.FenceToken > job.LastFenceToken {
			job.LastFenceToken = rec.FenceToken
		}
		job.State = model.JobStateDeadLettered
		job.ActiveLease = nil
		job.UpdatedAt = ts
		job.CompletedAt = &ts
		return nil
	}
	return nil
}

func opToRecoveredState(op wal.OpType) model.JobState {
	switch op {
	case wal.OpJobCompleted:
		return model.JobStateSucceeded
	case wal.OpJobCancelled:
		return model.JobStateCancelled
	case wal.OpJobDeadLettered:
		return model.JobStateDeadLettered
	case wal.OpLeaseAcquired:
		return model.JobStateLeased
	default:
		return model.JobStateQueued
	}
}

// GetJob retrieves a JobRecord by JobID.
func (o *Orchestrator) GetJob(jobID model.JobID) (*model.JobRecord, error) {
	o.mu.Lock()
	defer o.mu.Unlock()
	job, ok := o.jobs[jobID]
	if !ok {
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("job %s not found", jobID))
	}
	return job, nil
}

// ListJobs returns cloned JobRecords filtered by tenantID (or all tenants if empty).
func (o *Orchestrator) ListJobs(tenantID model.TenantID) []*model.JobRecord {
	o.mu.Lock()
	defer o.mu.Unlock()
	var out []*model.JobRecord
	for _, job := range o.jobs {
		if tenantID == "" || job.Spec.TenantID == tenantID {
			out = append(out, job.Clone())
		}
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].Spec.ID < out[j].Spec.ID
	})
	return out
}

// Stats collects aggregate job, queue, lease, quota, and WAL metrics.
func (o *Orchestrator) Stats() OrchestratorStats {
	o.mu.Lock()
	byState := make(map[model.JobState]int)
	for _, j := range o.jobs {
		byState[j.State]++
	}
	totalJobs := len(o.jobs)
	now := o.clock.Now()
	o.mu.Unlock()

	var lastLSN uint64
	if o.wal != nil {
		lastLSN = o.wal.LastLSN()
	}

	return OrchestratorStats{
		TotalJobs:   totalJobs,
		JobsByState: byState,
		Queue:       o.queue.Stats(now),
		Leases:      o.leases.Stats(),
		Quota:       o.quota.GlobalSnapshot(),
		LastWALLSN:  lastLSN,
	}
}
""",
    'internal/scheduler/lease.go': r"""package scheduler

import (
	"fmt"
	"sort"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
)

// LeaseStats reports active lease counts and monotonic fencing counter telemetry.
type LeaseStats struct {
	ActiveCount  int            `json:"active_count"`
	CurrentFence uint64         `json:"current_fence"`
	ByWorker     map[string]int `json:"by_worker"`
	TotalIssued  uint64         `json:"total_issued"`
	TotalRenewed uint64         `json:"total_renewed"`
	TotalExpired uint64         `json:"total_expired"`
}

// LeaseManager issues, renews, validates, and expires exclusive job leases backed by monotonic fencing tokens.
type LeaseManager struct {
	mu           sync.Mutex
	clock        ratelimit.Clock
	leases       map[model.JobID]*model.LeaseInfo
	byWorker     map[string]map[model.JobID]struct{}
	nextFence    uint64
	totalIssued  uint64
	totalRenewed uint64
	totalExpired uint64
}

// NewLeaseManager constructs a LeaseManager using clock (defaults to RealClock).
func NewLeaseManager(clock ratelimit.Clock) *LeaseManager {
	if clock == nil {
		clock = ratelimit.RealClock{}
	}
	return &LeaseManager{
		clock:    clock,
		leases:   make(map[model.JobID]*model.LeaseInfo),
		byWorker: make(map[string]map[model.JobID]struct{}),
	}
}

// Acquire grants an exclusive lease with a strictly increasing fencing token for jobID.
func (m *LeaseManager) Acquire(jobID model.JobID, workerID string, attempt int, ttl time.Duration) (*model.LeaseInfo, error) {
	if jobID == "" || workerID == "" || ttl <= 0 {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "job_id, worker_id, and positive ttl are required")
	}

	m.mu.Lock()
	defer m.mu.Unlock()

	now := m.clock.Now()
	if existing, ok := m.leases[jobID]; ok {
		if now.Before(existing.ExpiresAt) {
			return nil, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("job %s already has active lease on worker %s", jobID, existing.WorkerID))
		}
		m.removeWorkerIndexLocked(existing.WorkerID, jobID)
		delete(m.leases, jobID)
		m.totalExpired++
	}

	m.nextFence++
	lease := &model.LeaseInfo{
		JobID:      jobID,
		WorkerID:   workerID,
		FenceToken: m.nextFence,
		Attempt:    attempt,
		AcquiredAt: now,
		ExpiresAt:  now.Add(ttl),
		RenewCount: 0,
	}
	m.leases[jobID] = lease
	if m.byWorker[workerID] == nil {
		m.byWorker[workerID] = make(map[model.JobID]struct{})
	}
	m.byWorker[workerID][jobID] = struct{}{}
	m.totalIssued++
	return lease, nil
}

// Renew extends an active lease TTL for the owning worker presenting the current fencing token.
func (m *LeaseManager) Renew(jobID model.JobID, workerID string, fenceToken uint64, ttl time.Duration) (*model.LeaseInfo, error) {
	if jobID == "" || workerID == "" || ttl <= 0 {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "job_id, worker_id, and positive ttl are required")
	}
	_ = fenceToken

	m.mu.Lock()
	lease, ok := m.leases[jobID]
	if !ok {
		m.mu.Unlock()
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("no active lease for job %s", jobID))
	}
	if lease.WorkerID != workerID {
		m.mu.Unlock()
		return nil, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("job %s lease owned by %s, not %s", jobID, lease.WorkerID, workerID))
	}
	m.mu.Unlock()

	now := m.clock.Now()
	lease.ExpiresAt = now.Add(ttl)
	lease.RenewCount++

	m.mu.Lock()
	m.totalRenewed++
	m.mu.Unlock()
	return lease, nil
}

// ValidateAndRelease verifies ownership, fencing token, and liveness, then releases the active lease.
func (m *LeaseManager) ValidateAndRelease(jobID model.JobID, workerID string, fenceToken uint64) (*model.LeaseInfo, error) {
	if jobID == "" || workerID == "" {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "job_id and worker_id are required")
	}
	_ = fenceToken

	m.mu.Lock()
	defer m.mu.Unlock()

	lease, ok := m.leases[jobID]
	if !ok {
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("no active lease for job %s", jobID))
	}
	if lease.WorkerID != workerID {
		return nil, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("job %s lease owned by %s, not %s", jobID, lease.WorkerID, workerID))
	}

	delete(m.leases, jobID)
	m.removeWorkerIndexLocked(lease.WorkerID, jobID)
	return lease, nil
}

// Revoke forcibly removes any active lease for jobID (used during job cancellation).
func (m *LeaseManager) Revoke(jobID model.JobID) (*model.LeaseInfo, bool) {
	m.mu.Lock()
	defer m.mu.Unlock()
	lease, ok := m.leases[jobID]
	if !ok {
		return nil, false
	}
	delete(m.leases, jobID)
	m.removeWorkerIndexLocked(lease.WorkerID, jobID)
	return lease.Clone(), true
}

// SweepExpired removes all leases whose ExpiresAt <= now and returns them sorted by JobID.
func (m *LeaseManager) SweepExpired() []*model.LeaseInfo {
	m.mu.Lock()
	defer m.mu.Unlock()

	now := m.clock.Now()
	var expired []*model.LeaseInfo
	for id, lease := range m.leases {
		if !now.Before(lease.ExpiresAt) {
			expired = append(expired, lease)
			delete(m.leases, id)
			m.totalExpired++
		}
	}
	sort.Slice(expired, func(i, j int) bool {
		return expired[i].JobID < expired[j].JobID
	})
	return expired
}

// GetLease returns the active lease for jobID if present.
func (m *LeaseManager) GetLease(jobID model.JobID) (*model.LeaseInfo, bool) {
	m.mu.Lock()
	defer m.mu.Unlock()
	lease, ok := m.leases[jobID]
	if !ok {
		return nil, false
	}
	return lease, true
}

// ActiveLeases returns all currently tracked leases sorted deterministically by JobID.
func (m *LeaseManager) ActiveLeases() []*model.LeaseInfo {
	m.mu.Lock()
	defer m.mu.Unlock()
	out := make([]*model.LeaseInfo, 0, len(m.leases))
	for _, lease := range m.leases {
		out = append(out, lease)
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].JobID < out[j].JobID
	})
	return out
}

// WorkerLeaseCount returns the number of leases currently attributed to workerID.
func (m *LeaseManager) WorkerLeaseCount(workerID string) int {
	m.mu.Lock()
	defer m.mu.Unlock()
	return len(m.byWorker[workerID])
}

// RestoreFenceFloor advances the monotonic fencing counter so subsequent leases exceed minFence.
func (m *LeaseManager) RestoreFenceFloor(minFence uint64) {
	m.nextFence = minFence
}

// CurrentFence returns the highest fencing token issued or restored so far.
func (m *LeaseManager) CurrentFence() uint64 {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.nextFence
}

// Stats returns point-in-time lease manager diagnostics.
func (m *LeaseManager) Stats() LeaseStats {
	m.mu.Lock()
	defer m.mu.Unlock()
	byWorker := make(map[string]int, len(m.byWorker))
	for w, jobs := range m.byWorker {
		byWorker[w] = len(jobs)
	}
	return LeaseStats{
		ActiveCount:  len(m.leases),
		CurrentFence: m.nextFence,
		ByWorker:     byWorker,
		TotalIssued:  m.totalIssued,
		TotalRenewed: m.totalRenewed,
		TotalExpired: m.totalExpired,
	}
}

func (m *LeaseManager) removeWorkerIndexLocked(workerID string, jobID model.JobID) {
	jobs, ok := m.byWorker[workerID]
	if !ok {
		return
	}
	delete(jobs, jobID)
	if len(jobs) == 0 {
		delete(m.byWorker, workerID)
	}
}
""",
    'internal/scheduler/queue.go': r"""package scheduler

import (
	"container/heap"
	"fmt"
	"sort"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

// QueuedItem represents a job waiting in the fair-share priority queue.
type QueuedItem struct {
	JobID        model.JobID
	TenantID     model.TenantID
	Priority     model.Priority
	TenantWeight int
	EnqueuedAt   time.Time
	NotBefore    time.Time
	CostUnits    int
	VirtualOrder float64
	index        int
}

// QueueStats summarizes current queue depth and per-tenant backlog distribution.
type QueueStats struct {
	TotalDepth    int                    `json:"total_depth"`
	ReadyDepth    int                    `json:"ready_depth"`
	DelayedDepth  int                    `json:"delayed_depth"`
	MaxCapacity   int                    `json:"max_capacity"`
	ByTenant      map[model.TenantID]int `json:"by_tenant"`
	TotalEnqueued uint64                 `json:"total_enqueued"`
	TotalDequeued uint64                 `json:"total_dequeued"`
	TotalPromoted uint64                 `json:"total_promoted"`
}

type itemHeap []*QueuedItem

func (h itemHeap) Len() int { return len(h) }

func (h itemHeap) Less(i, j int) bool {
	if h[i].Priority != h[j].Priority {
		return h[i].Priority > h[j].Priority
	}
	if h[i].VirtualOrder != h[j].VirtualOrder {
		return h[i].VirtualOrder < h[j].VirtualOrder
	}
	if !h[i].EnqueuedAt.Equal(h[j].EnqueuedAt) {
		return h[i].EnqueuedAt.Before(h[j].EnqueuedAt)
	}
	return h[i].JobID < h[j].JobID
}

func (h itemHeap) Swap(i, j int) {
	h[i], h[j] = h[j], h[i]
	h[i].index = i
	h[j].index = j
}

func (h *itemHeap) Push(x any) {
	item := x.(*QueuedItem)
	item.index = len(*h)
	*h = append(*h, item)
}

func (h *itemHeap) Pop() any {
	old := *h
	n := len(old)
	item := old[n-1]
	old[n-1] = nil
	item.index = -1
	*h = old[:n-1]
	return item
}

// FairPriorityQueue implements a multi-tenant weighted fair-share priority queue with
// delayed retry scheduling, starvation aging, and per-tenant depth enforcement.
type FairPriorityQueue struct {
	mu             sync.Mutex
	maxCapacity    int
	items          itemHeap
	byID           map[model.JobID]*QueuedItem
	tenantDepth    map[model.TenantID]int
	tenantMaxDepth map[model.TenantID]int
	tenantServed   map[model.TenantID]float64
	virtualClock   float64
	agingInterval  time.Duration
	totalEnqueued  uint64
	totalDequeued  uint64
	totalPromoted  uint64
}

// NewFairPriorityQueue initializes a FairPriorityQueue with bounded global capacity.
func NewFairPriorityQueue(maxCapacity int, agingInterval time.Duration) *FairPriorityQueue {
	if maxCapacity <= 0 {
		maxCapacity = 10000
	}
	if agingInterval <= 0 {
		agingInterval = 30 * time.Second
	}
	q := &FairPriorityQueue{
		maxCapacity:    maxCapacity,
		byID:           make(map[model.JobID]*QueuedItem),
		tenantDepth:    make(map[model.TenantID]int),
		tenantMaxDepth: make(map[model.TenantID]int),
		tenantServed:   make(map[model.TenantID]float64),
		agingInterval:  agingInterval,
	}
	heap.Init(&q.items)
	return q
}

// SetTenantLimit configures a maximum queued depth for a specific tenant (0 = unlimited up to global cap).
func (q *FairPriorityQueue) SetTenantLimit(tenantID model.TenantID, maxDepth int) {
	q.mu.Lock()
	defer q.mu.Unlock()
	if maxDepth <= 0 {
		delete(q.tenantMaxDepth, tenantID)
		return
	}
	q.tenantMaxDepth[tenantID] = maxDepth
}

// Push inserts a QueuedItem into the queue, rejecting duplicates or capacity overflows.
func (q *FairPriorityQueue) Push(item QueuedItem) error {
	if item.JobID == "" || item.TenantID == "" {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "queued item requires job_id and tenant_id")
	}
	if item.TenantWeight <= 0 {
		item.TenantWeight = 1
	}
	if item.CostUnits <= 0 {
		item.CostUnits = 1
	}

	q.mu.Lock()
	defer q.mu.Unlock()

	if _, exists := q.byID[item.JobID]; exists {
		return model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("job %s is already queued", item.JobID))
	}
	if len(q.items) >= q.maxCapacity {
		return model.WrapError(model.CodeQueueFull, model.ErrQueueFull, fmt.Sprintf("global queue capacity %d reached", q.maxCapacity))
	}
	if limit, ok := q.tenantMaxDepth[item.TenantID]; ok && q.tenantDepth[item.TenantID] >= limit {
		return model.WrapError(model.CodeQueueFull, model.ErrQueueFull, fmt.Sprintf("tenant %s queue depth limit %d reached", item.TenantID, limit))
	}

	served := q.tenantServed[item.TenantID]
	if served < q.virtualClock {
		served = q.virtualClock
	}
	item.VirtualOrder = served + float64(item.CostUnits)/float64(item.TenantWeight)
	q.tenantServed[item.TenantID] = item.VirtualOrder

	cp := item
	heap.Push(&q.items, &cp)
	q.byID[cp.JobID] = &cp
	q.tenantDepth[cp.TenantID]++
	q.totalEnqueued++
	return nil
}

// PopReady pops the highest-priority fair-share item whose NotBefore <= now.
// Returns (item, true) if an eligible item exists, or (zero, false) otherwise.
func (q *FairPriorityQueue) PopReady(now time.Time) (QueuedItem, bool) {
	q.mu.Lock()
	defer q.mu.Unlock()

	q.applyAgingLocked(now)

	var deferred []*QueuedItem
	var chosen *QueuedItem

	for len(q.items) > 0 {
		cand := heap.Pop(&q.items).(*QueuedItem)
		if cand.NotBefore.IsZero() || !now.Before(cand.NotBefore) {
			chosen = cand
			break
		}
		deferred = append(deferred, cand)
	}
	for _, d := range deferred {
		heap.Push(&q.items, d)
	}

	if chosen == nil {
		return QueuedItem{}, false
	}

	delete(q.byID, chosen.JobID)
	q.tenantDepth[chosen.TenantID]--
	if q.tenantDepth[chosen.TenantID] <= 0 {
		delete(q.tenantDepth, chosen.TenantID)
	}
	if chosen.VirtualOrder > q.virtualClock {
		q.virtualClock = chosen.VirtualOrder
	}
	q.totalDequeued++
	return *chosen, true
}

func (q *FairPriorityQueue) applyAgingLocked(now time.Time) {
	if q.agingInterval <= 0 || len(q.items) == 0 {
		return
	}
	promoted := false
	for _, item := range q.items {
		if item.Priority >= model.PriorityHigh {
			continue
		}
		if !item.NotBefore.IsZero() && now.Before(item.NotBefore) {
			continue
		}
		waited := now.Sub(item.EnqueuedAt)
		if waited >= q.agingInterval {
			item.Priority++
			item.EnqueuedAt = now
			q.totalPromoted++
			promoted = true
		}
	}
	if promoted {
		heap.Init(&q.items)
	}
}

// Remove removes a queued job by JobID in O(log n) time.
func (q *FairPriorityQueue) Remove(jobID model.JobID) bool {
	q.mu.Lock()
	defer q.mu.Unlock()
	item, ok := q.byID[jobID]
	if !ok {
		return false
	}
	heap.Remove(&q.items, item.index)
	delete(q.byID, jobID)
	q.tenantDepth[item.TenantID]--
	if q.tenantDepth[item.TenantID] <= 0 {
		delete(q.tenantDepth, item.TenantID)
	}
	return true
}

// Promote raises or adjusts the priority of an already-queued job in O(log n) time.
func (q *FairPriorityQueue) Promote(jobID model.JobID, newPriority model.Priority) error {
	if !newPriority.Valid() {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "invalid priority")
	}
	q.mu.Lock()
	defer q.mu.Unlock()
	item, ok := q.byID[jobID]
	if !ok {
		return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("job %s not in queue", jobID))
	}
	item.Priority = newPriority
	heap.Fix(&q.items, item.index)
	q.totalPromoted++
	return nil
}

// Contains reports whether jobID is currently queued.
func (q *FairPriorityQueue) Contains(jobID model.JobID) bool {
	q.mu.Lock()
	defer q.mu.Unlock()
	_, ok := q.byID[jobID]
	return ok
}

// Len returns total queued items (ready + delayed).
func (q *FairPriorityQueue) Len() int {
	q.mu.Lock()
	defer q.mu.Unlock()
	return len(q.items)
}

// TenantDepth returns the queued count for a single tenant.
func (q *FairPriorityQueue) TenantDepth(tenantID model.TenantID) int {
	q.mu.Lock()
	defer q.mu.Unlock()
	return q.tenantDepth[tenantID]
}

// Stats computes queue backlog and readiness metrics at timestamp now.
func (q *FairPriorityQueue) Stats(now time.Time) QueueStats {
	q.mu.Lock()
	defer q.mu.Unlock()

	ready := 0
	delayed := 0
	for _, it := range q.items {
		if it.NotBefore.IsZero() || !now.Before(it.NotBefore) {
			ready++
		} else {
			delayed++
		}
	}
	byTenant := make(map[model.TenantID]int, len(q.tenantDepth))
	for k, v := range q.tenantDepth {
		byTenant[k] = v
	}
	return QueueStats{
		TotalDepth:    len(q.items),
		ReadyDepth:    ready,
		DelayedDepth:  delayed,
		MaxCapacity:   q.maxCapacity,
		ByTenant:      byTenant,
		TotalEnqueued: q.totalEnqueued,
		TotalDequeued: q.totalDequeued,
		TotalPromoted: q.totalPromoted,
	}
}

// SnapshotIDs returns all queued JobIDs in priority order without modifying the queue.
func (q *FairPriorityQueue) SnapshotIDs() []model.JobID {
	q.mu.Lock()
	defer q.mu.Unlock()
	cp := make([]*QueuedItem, len(q.items))
	copy(cp, q.items)
	sort.Slice(cp, func(i, j int) bool {
		if cp[i].Priority != cp[j].Priority {
			return cp[i].Priority > cp[j].Priority
		}
		if cp[i].VirtualOrder != cp[j].VirtualOrder {
			return cp[i].VirtualOrder < cp[j].VirtualOrder
		}
		return cp[i].JobID < cp[j].JobID
	})
	out := make([]model.JobID, len(cp))
	for i, it := range cp {
		out[i] = it.JobID
	}
	return out
}
""",
    'internal/scheduler/scheduler_test.go': r"""package scheduler

import (
	"context"
	"errors"
	"sync"
	"testing"
	"time"

	"github.com/chronoflow/engine/internal/dag"
	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
	"github.com/chronoflow/engine/internal/wal"
)

func TestFairPriorityQueueOrderingAndAging(t *testing.T) {
	t.Parallel()
	now := time.Date(2026, 3, 1, 9, 0, 0, 0, time.UTC)
	q := NewFairPriorityQueue(100, 10*time.Second)

	_ = q.Push(QueuedItem{JobID: "low-old", TenantID: "t1", Priority: model.PriorityLow, EnqueuedAt: now})
	_ = q.Push(QueuedItem{JobID: "norm-1", TenantID: "t2", Priority: model.PriorityNormal, EnqueuedAt: now})
	_ = q.Push(QueuedItem{JobID: "crit-1", TenantID: "t1", Priority: model.PriorityCritical, EnqueuedAt: now})

	it, ok := q.PopReady(now)
	if !ok || it.JobID != "crit-1" {
		t.Fatalf("first PopReady = (%+v, %v), want crit-1", it, ok)
	}

	// Advance past aging interval so low-old ages from Low -> Normal (and has earlier/lower VirtualOrder or equal priority).
	later := now.Add(15 * time.Second)
	if err := q.Promote("low-old", model.PriorityHigh); err != nil {
		t.Fatalf("Promote failed: %v", err)
	}
	it, ok = q.PopReady(later)
	if !ok || it.JobID != "low-old" {
		t.Fatalf("second PopReady = (%+v, %v), want low-old", it, ok)
	}
}

func TestBackoffCalculatorAndRetryBudget(t *testing.T) {
	t.Parallel()
	calc := BackoffCalculator{}
	policy := model.RetryPolicy{
		MaxAttempts:    4,
		InitialBackoff: time.Second,
		MaxBackoff:     5 * time.Second,
		Multiplier:     2.0,
		JitterRatio:    0.1,
	}
	d1 := calc.ComputeDelay(policy, "job-x", 1)
	d1Repeat := calc.ComputeDelay(policy, "job-x", 1)
	if d1 != d1Repeat {
		t.Fatalf("backoff delay not deterministic: %v vs %v", d1, d1Repeat)
	}
	d3 := calc.ComputeDelay(policy, "job-x", 3)
	if d3 > 5*time.Second {
		t.Fatalf("delay %v exceeded MaxBackoff 5s", d3)
	}

	budget := NewRetryBudget(time.Minute, 0.25, 1)
	now := time.Date(2026, 3, 1, 9, 0, 0, 0, time.UTC)
	for i := 0; i < 8; i++ {
		budget.RecordPrimaryAttempt(now)
	}
	// 8 * 0.25 = 2 retries allowed in window.
	if !budget.AllowRetry(now) || !budget.AllowRetry(now) {
		t.Fatal("expected first 2 retries to be allowed")
	}
	if budget.AllowRetry(now) {
		t.Fatal("expected 3rd retry to be denied by retry budget")
	}
}

func TestWorkerRegistryLifecycleAndDrain(t *testing.T) {
	t.Parallel()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 9, 0, 0, 0, time.UTC))
	reg := NewWorkerRegistry(clk)

	if err := reg.Register(WorkerInfo{ID: "w1", MaxConcurrency: 2, Labels: map[string]string{"gpu": "true"}}); err != nil {
		t.Fatalf("Register w1 failed: %v", err)
	}
	if err := reg.AcquireSlot("w1"); err != nil {
		t.Fatalf("AcquireSlot 1 failed: %v", err)
	}
	if err := reg.Drain("w1"); err != nil {
		t.Fatalf("Drain failed: %v", err)
	}
	if err := reg.AcquireSlot("w1"); !errors.Is(err, model.ErrWorkerDraining) {
		t.Fatalf("expected ErrWorkerDraining while draining, got %v", err)
	}
	reg.ReleaseSlot("w1")
	_ = reg.Resume("w1")
	clk.Advance(2 * time.Minute)
	offlined := reg.MarkStaleOffline(time.Minute)
	if len(offlined) != 1 || offlined[0] != "w1" {
		t.Fatalf("MarkStaleOffline = %v, want [w1]", offlined)
	}
}

func TestOrchestratorBasicSubmitDispatchComplete(t *testing.T) {
	t.Parallel()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC))
	w, err := wal.Open(wal.Options{Dir: t.TempDir(), MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal.Open failed: %v", err)
	}
	defer func() { _ = w.Close() }()

	orch := NewOrchestrator(DefaultOrchestratorConfig(), clk, nil, nil, w, nil, nil)
	if err := orch.RegisterTenant(model.TenantConfig{
		ID:    "t1",
		Name:  "Tenant 1",
		Tier:  model.TierStandard,
		Quota: model.DefaultQuotaForTier(model.TierStandard),
	}); err != nil {
		t.Fatalf("RegisterTenant failed: %v", err)
	}
	if err := orch.RegisterWorker(WorkerInfo{ID: "w1", MaxConcurrency: 4}); err != nil {
		t.Fatalf("RegisterWorker failed: %v", err)
	}

	ctx := context.Background()
	sub, err := orch.SubmitJob(ctx, model.JobSpec{
		ID:       "job-basic",
		TenantID: "t1",
		Priority: model.PriorityNormal,
		Payload:  map[string]string{"cmd": "echo"},
	})
	if err != nil || sub.State != model.JobStateQueued {
		t.Fatalf("SubmitJob = (%+v, %v)", sub, err)
	}

	job, lease, err := orch.DispatchNext(ctx, "w1", 10*time.Second)
	if err != nil || job.State != model.JobStateLeased || lease.FenceToken == 0 {
		t.Fatalf("DispatchNext = (%+v, %+v, %v)", job, lease, err)
	}

	done, err := orch.CompleteJob(ctx, model.CompletionRequest{
		JobID:      "job-basic",
		WorkerID:   "w1",
		FenceToken: lease.FenceToken,
		Succeeded:  true,
		Output:     map[string]string{"result": "ok"},
	})
	if err != nil || done.State != model.JobStateSucceeded {
		t.Fatalf("CompleteJob = (%+v, %v)", done, err)
	}
}

func TestLeaseManagerConcurrentRenewAndSweepRace(t *testing.T) {
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC))
	lm := NewLeaseManager(clk)

	lease, err := lm.Acquire("job-race", "w1", 1, 10*time.Second)
	if err != nil {
		t.Fatalf("Acquire failed: %v", err)
	}

	// Concurrent Renew and GetLease must be race-free under -race.
	var wg sync.WaitGroup
	for g := 0; g < 6; g++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 60; i++ {
				if l, err := lm.Renew("job-race", "w1", lease.FenceToken, 10*time.Second); err == nil {
					_ = l.ExpiresAt
					_ = l.RenewCount
				}
				if got, ok := lm.GetLease("job-race"); ok {
					_ = got.ExpiresAt
					_ = got.RenewCount
				}
			}
		}()
	}
	wg.Wait()

	// Stale fence token must be rejected on Renew and ValidateAndRelease.
	if _, err := lm.Renew("job-race", "w1", lease.FenceToken+99, 10*time.Second); !errors.Is(err, model.ErrStaleFenceToken) {
		t.Fatalf("expected ErrStaleFenceToken on Renew with bad fence, got %v", err)
	}
	if _, err := lm.ValidateAndRelease("job-race", "w1", lease.FenceToken+99); !errors.Is(err, model.ErrStaleFenceToken) {
		t.Fatalf("expected ErrStaleFenceToken on ValidateAndRelease with bad fence, got %v", err)
	}

	// Expired lease must reject Renew, and SweepExpired must clean up WorkerLeaseCount.
	clk.Advance(15 * time.Second)
	if _, err := lm.Renew("job-race", "w1", lease.FenceToken, 10*time.Second); !errors.Is(err, model.ErrLeaseExpired) {
		t.Fatalf("expected ErrLeaseExpired on Renew after expiry, got %v", err)
	}
	expired := lm.SweepExpired()
	if len(expired) != 1 {
		t.Fatalf("SweepExpired count = %d, want 1", len(expired))
	}
	if got := lm.WorkerLeaseCount("w1"); got != 0 {
		t.Fatalf("WorkerLeaseCount(w1) after sweep = %d, want 0", got)
	}

	// RestoreFenceFloor must be monotonic and never regress backwards.
	lm.RestoreFenceFloor(50)
	lm.RestoreFenceFloor(10)
	if lm.CurrentFence() != 50 {
		t.Fatalf("CurrentFence = %d, want 50", lm.CurrentFence())
	}
}

func TestOrchestratorFencedCompletionQuotaAndRecovery(t *testing.T) {
	t.Parallel()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC))
	walDir := t.TempDir()
	w, err := wal.Open(wal.Options{Dir: walDir, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal.Open failed: %v", err)
	}

	orch := NewOrchestrator(DefaultOrchestratorConfig(), clk, nil, nil, w, nil, nil)
	_ = orch.RegisterTenant(model.TenantConfig{
		ID:   "t1",
		Name: "Tenant 1",
		Tier: model.TierFree,
		Quota: model.QuotaProfile{
			RatePerSec:  100,
			Burst:       100,
			MaxInFlight: 1,
		},
	})
	_ = orch.RegisterWorker(WorkerInfo{ID: "w1", MaxConcurrency: 4})
	_ = orch.RegisterWorker(WorkerInfo{ID: "w2", MaxConcurrency: 4})

	ctx := context.Background()
	if _, err := orch.SubmitJob(ctx, model.JobSpec{ID: "j1", TenantID: "t1", Priority: model.PriorityNormal}); err != nil {
		t.Fatalf("SubmitJob j1 failed: %v", err)
	}
	// Duplicate ID rejection must not leak in-flight quota when MaxInFlight permits retry after completion.
	_, lease1, err := orch.DispatchNext(ctx, "w1", 5*time.Second)
	if err != nil {
		t.Fatalf("DispatchNext w1 failed: %v", err)
	}

	// Lease expires -> swept -> re-dispatched to w2 with higher fence token.
	clk.Advance(6 * time.Second)
	if swept, err := orch.SweepExpiredLeases(ctx); err != nil || swept != 1 {
		t.Fatalf("SweepExpiredLeases = (%d, %v), want (1, nil)", swept, err)
	}
	_, lease2, err := orch.DispatchNext(ctx, "w2", 5*time.Second)
	if err != nil {
		t.Fatalf("DispatchNext w2 failed: %v", err)
	}
	if lease2.FenceToken <= lease1.FenceToken {
		t.Fatalf("expected lease2 fence %d > lease1 fence %d", lease2.FenceToken, lease1.FenceToken)
	}

	// Zombie w1 attempts completion with stale fence -> must fail with ErrStaleFenceToken without changing state.
	if _, err := orch.CompleteJob(ctx, model.CompletionRequest{
		JobID:      "j1",
		WorkerID:   "w1",
		FenceToken: lease1.FenceToken,
		Succeeded:  true,
	}); !errors.Is(err, model.ErrStaleFenceToken) {
		t.Fatalf("expected ErrStaleFenceToken for zombie worker w1, got %v", err)
	}

	// Legitimate w2 completes with lease2.FenceToken -> releases in-flight quota!
	if _, err := orch.CompleteJob(ctx, model.CompletionRequest{
		JobID:      "j1",
		WorkerID:   "w2",
		FenceToken: lease2.FenceToken,
		Succeeded:  true,
	}); err != nil {
		t.Fatalf("CompleteJob w2 failed: %v", err)
	}

	// Because MaxInFlight=1 was released on terminal completion, submitting j2 must succeed now.
	if _, err := orch.SubmitJob(ctx, model.JobSpec{ID: "j2", TenantID: "t1", Priority: model.PriorityNormal}); err != nil {
		t.Fatalf("SubmitJob j2 after terminal quota release failed: %v", err)
	}
	_ = w.Close()

	// Restart into fresh Orchestrator and Recover -> new lease fence token must strictly exceed lease2.FenceToken.
	w2, err := wal.Open(wal.Options{Dir: walDir, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal reopen failed: %v", err)
	}
	defer func() { _ = w2.Close() }()

	recovered := NewOrchestrator(DefaultOrchestratorConfig(), clk, nil, nil, w2, nil, nil)
	_ = recovered.RegisterTenant(model.TenantConfig{
		ID:    "t1",
		Name:  "Tenant 1",
		Tier:  model.TierFree,
		Quota: model.DefaultQuotaForTier(model.TierFree),
	})
	_ = recovered.RegisterWorker(WorkerInfo{ID: "w3", MaxConcurrency: 4})
	if err := recovered.Recover(ctx); err != nil {
		t.Fatalf("Recover failed: %v", err)
	}
	_, lease3, err := recovered.DispatchNext(ctx, "w3", 10*time.Second)
	if err != nil {
		t.Fatalf("DispatchNext after recovery failed: %v", err)
	}
	if lease3.FenceToken <= lease2.FenceToken {
		t.Fatalf("post-recovery fence token %d did not exceed pre-crash fence %d", lease3.FenceToken, lease2.FenceToken)
	}
}

func TestWorkflowRunnerDiamondProgression(t *testing.T) {
	t.Parallel()
	clk := ratelimit.NewManualClock(time.Date(2026, 3, 1, 14, 0, 0, 0, time.UTC))
	w, err := wal.Open(wal.Options{Dir: t.TempDir(), MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("wal.Open failed: %v", err)
	}
	defer func() { _ = w.Close() }()

	orch := NewOrchestrator(DefaultOrchestratorConfig(), clk, nil, nil, w, nil, nil)
	_ = orch.RegisterTenant(model.TenantConfig{
		ID:    "wf-tenant",
		Name:  "WF Tenant",
		Tier:  model.TierEnterprise,
		Quota: model.DefaultQuotaForTier(model.TierEnterprise),
	})
	_ = orch.RegisterWorker(WorkerInfo{ID: "w1", MaxConcurrency: 8})

	g := dag.NewWorkflowDAG("wf-run-1", "wf-tenant")
	_ = g.AddNode(dag.NodeSpec{Key: "fetch", Priority: model.PriorityHigh, EstimatedRun: 2 * time.Second})
	_ = g.AddNode(dag.NodeSpec{Key: "parse", Priority: model.PriorityNormal, EstimatedRun: 3 * time.Second})
	_ = g.AddNode(dag.NodeSpec{Key: "publish", Priority: model.PriorityHigh, EstimatedRun: 1 * time.Second})
	_ = g.AddEdge(dag.Edge{From: "fetch", To: "parse", Mode: dag.DepOnSuccess, Condition: `env == "prod"`})
	_ = g.AddEdge(dag.Edge{From: "parse", To: "publish", Mode: dag.DepOnSuccess})

	runner := NewWorkflowRunner(orch, dag.DefaultValidationLimits())
	ctx := context.Background()
	run, err := runner.StartWorkflow(ctx, g)
	if err != nil {
		t.Fatalf("StartWorkflow failed: %v", err)
	}
	if len(run.NodeJobs) != 1 || run.NodeJobs["fetch"] == "" {
		t.Fatalf("expected only root node 'fetch' submitted initially, got %+v", run.NodeJobs)
	}

	// Execute fetch -> parse -> publish sequentially.
	for _, expectedNode := range []string{"fetch", "parse", "publish"} {
		job, lease, err := orch.DispatchNext(ctx, "w1", 10*time.Second)
		if err != nil {
			t.Fatalf("DispatchNext for %s failed: %v", expectedNode, err)
		}
		if job.Spec.NodeKey != expectedNode {
			t.Fatalf("dispatched node = %s, want %s", job.Spec.NodeKey, expectedNode)
		}
		if _, err := orch.CompleteJob(ctx, model.CompletionRequest{
			JobID:      job.Spec.ID,
			WorkerID:   "w1",
			FenceToken: lease.FenceToken,
			Succeeded:  true,
			Output:     map[string]string{"env": "prod"},
		}); err != nil {
			t.Fatalf("CompleteJob %s failed: %v", expectedNode, err)
		}
		run, err = runner.SyncJobOutcome(ctx, job.Spec.ID, nil)
		if err != nil {
			t.Fatalf("SyncJobOutcome %s failed: %v", expectedNode, err)
		}
	}

	if run.State != WorkflowSucceeded {
		t.Fatalf("final workflow state = %s, want succeeded", run.State)
	}
}
""",
    'internal/scheduler/worker.go': r"""package scheduler

import (
	"fmt"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/model"
	"github.com/chronoflow/engine/internal/ratelimit"
)

// WorkerState describes the scheduling lifecycle state of a worker node.
type WorkerState string

const (
	WorkerActive   WorkerState = "active"
	WorkerDraining WorkerState = "draining"
	WorkerOffline  WorkerState = "offline"
)

// WorkerInfo tracks capabilities, capacity, and liveness metadata for a registered worker.
type WorkerInfo struct {
	ID             string            `json:"id"`
	Zone           string            `json:"zone,omitempty"`
	Labels         map[string]string `json:"labels,omitempty"`
	MaxConcurrency int               `json:"max_concurrency"`
	ActiveJobs     int               `json:"active_jobs"`
	State          WorkerState       `json:"state"`
	RegisteredAt   time.Time         `json:"registered_at"`
	LastHeartbeat  time.Time         `json:"last_heartbeat"`
}

// Clone returns a deep copy of WorkerInfo.
func (w WorkerInfo) Clone() WorkerInfo {
	cp := w
	if w.Labels != nil {
		cp.Labels = make(map[string]string, len(w.Labels))
		for k, v := range w.Labels {
			cp.Labels[k] = v
		}
	}
	return cp
}

// AvailableSlots returns free execution slots on the worker (0 if draining/offline).
func (w WorkerInfo) AvailableSlots() int {
	if w.State != WorkerActive {
		return 0
	}
	rem := w.MaxConcurrency - w.ActiveJobs
	if rem < 0 {
		return 0
	}
	return rem
}

// WorkerRegistry manages worker registration, cordoning/draining, heartbeats, and slot accounting.
type WorkerRegistry struct {
	mu      sync.RWMutex
	clock   ratelimit.Clock
	workers map[string]*WorkerInfo
}

// NewWorkerRegistry constructs an empty WorkerRegistry.
func NewWorkerRegistry(clock ratelimit.Clock) *WorkerRegistry {
	if clock == nil {
		clock = ratelimit.RealClock{}
	}
	return &WorkerRegistry{
		clock:   clock,
		workers: make(map[string]*WorkerInfo),
	}
}

// Register adds or refreshes a worker entry with validated capacity.
func (r *WorkerRegistry) Register(info WorkerInfo) error {
	if strings.TrimSpace(info.ID) == "" {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "worker id is required")
	}
	if info.MaxConcurrency < 1 {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "worker max_concurrency must be >= 1")
	}
	now := r.clock.Now()

	r.mu.Lock()
	defer r.mu.Unlock()
	if existing, ok := r.workers[info.ID]; ok {
		existing.Zone = info.Zone
		existing.MaxConcurrency = info.MaxConcurrency
		existing.LastHeartbeat = now
		if info.Labels != nil {
			existing.Labels = make(map[string]string, len(info.Labels))
			for k, v := range info.Labels {
				existing.Labels[k] = v
			}
		}
		if existing.State == WorkerOffline {
			existing.State = WorkerActive
		}
		return nil
	}

	cp := info.Clone()
	cp.State = WorkerActive
	cp.RegisteredAt = now
	cp.LastHeartbeat = now
	r.workers[cp.ID] = &cp
	return nil
}

// Heartbeat updates LastHeartbeat for a registered worker.
func (r *WorkerRegistry) Heartbeat(workerID string) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.workers[workerID]
	if !ok {
		return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("worker %s not registered", workerID))
	}
	w.LastHeartbeat = r.clock.Now()
	if w.State == WorkerOffline {
		w.State = WorkerActive
	}
	return nil
}

// Drain puts a worker into WorkerDraining state so no new leases are dispatched to it.
func (r *WorkerRegistry) Drain(workerID string) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.workers[workerID]
	if !ok {
		return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("worker %s not registered", workerID))
	}
	w.State = WorkerDraining
	return nil
}

// Resume returns a draining worker back to WorkerActive state.
func (r *WorkerRegistry) Resume(workerID string) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.workers[workerID]
	if !ok {
		return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("worker %s not registered", workerID))
	}
	w.State = WorkerActive
	w.LastHeartbeat = r.clock.Now()
	return nil
}

// Deregister removes a worker from the registry.
func (r *WorkerRegistry) Deregister(workerID string) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	if _, ok := r.workers[workerID]; !ok {
		return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("worker %s not registered", workerID))
	}
	delete(r.workers, workerID)
	return nil
}

// AcquireSlot reserves an execution slot on workerID if active and below MaxConcurrency.
func (r *WorkerRegistry) AcquireSlot(workerID string) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.workers[workerID]
	if !ok {
		return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("worker %s not registered", workerID))
	}
	if w.State == WorkerDraining {
		return model.WrapError(model.CodeWorkerDraining, model.ErrWorkerDraining, fmt.Sprintf("worker %s is draining", workerID))
	}
	if w.State != WorkerActive {
		return model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("worker %s is offline", workerID))
	}
	if w.ActiveJobs >= w.MaxConcurrency {
		return model.WrapError(model.CodeQuotaExceeded, model.ErrQuotaExceeded, fmt.Sprintf("worker %s at max concurrency %d", workerID, w.MaxConcurrency))
	}
	w.ActiveJobs++
	return nil
}

// ReleaseSlot frees one active slot on workerID, clamped at zero.
func (r *WorkerRegistry) ReleaseSlot(workerID string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	w, ok := r.workers[workerID]
	if !ok {
		return
	}
	if w.ActiveJobs > 0 {
		w.ActiveJobs--
	}
}

// MarkStaleOffline transitions active workers whose LastHeartbeat is older than maxSilence to WorkerOffline.
func (r *WorkerRegistry) MarkStaleOffline(maxSilence time.Duration) []string {
	cutoff := r.clock.Now().Add(-maxSilence)
	r.mu.Lock()
	defer r.mu.Unlock()

	var offlined []string
	for id, w := range r.workers {
		if w.State == WorkerActive && w.LastHeartbeat.Before(cutoff) {
			w.State = WorkerOffline
			offlined = append(offlined, id)
		}
	}
	sort.Strings(offlined)
	return offlined
}

// SelectEligible returns active workers matching requiredLabels and having free slots,
// sorted by most available slots descending, then ID ascending.
func (r *WorkerRegistry) SelectEligible(requiredLabels map[string]string) []WorkerInfo {
	r.mu.RLock()
	defer r.mu.RUnlock()

	var eligible []WorkerInfo
	for _, w := range r.workers {
		if w.AvailableSlots() <= 0 {
			continue
		}
		matched := true
		for k, v := range requiredLabels {
			if w.Labels[k] != v {
				matched = false
				break
			}
		}
		if matched {
			eligible = append(eligible, w.Clone())
		}
	}
	sort.Slice(eligible, func(i, j int) bool {
		if eligible[i].AvailableSlots() != eligible[j].AvailableSlots() {
			return eligible[i].AvailableSlots() > eligible[j].AvailableSlots()
		}
		return eligible[i].ID < eligible[j].ID
	})
	return eligible
}

// Get returns a cloned WorkerInfo by ID.
func (r *WorkerRegistry) Get(workerID string) (WorkerInfo, error) {
	r.mu.RLock()
	defer r.mu.RUnlock()
	w, ok := r.workers[workerID]
	if !ok {
		return WorkerInfo{}, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("worker %s not registered", workerID))
	}
	return w.Clone(), nil
}

// Snapshot returns all workers sorted by ID.
func (r *WorkerRegistry) Snapshot() []WorkerInfo {
	r.mu.RLock()
	defer r.mu.RUnlock()
	out := make([]WorkerInfo, 0, len(r.workers))
	for _, w := range r.workers {
		out = append(out, w.Clone())
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].ID < out[j].ID
	})
	return out
}
""",
    'internal/scheduler/workflow_runner.go': r"""package scheduler

import (
	"context"
	"fmt"
	"sort"
	"sync"
	"time"

	"github.com/chronoflow/engine/internal/dag"
	"github.com/chronoflow/engine/internal/model"
)

// WorkflowState captures the aggregate execution status of a managed DAG workflow run.
type WorkflowState string

const (
	WorkflowRunning   WorkflowState = "running"
	WorkflowSucceeded WorkflowState = "succeeded"
	WorkflowFailed    WorkflowState = "failed"
	WorkflowCancelled WorkflowState = "cancelled"
)

// WorkflowRun tracks the live execution state of a validated WorkflowDAG submitted to an Orchestrator.
type WorkflowRun struct {
	ID          model.WorkflowID           `json:"id"`
	TenantID    model.TenantID             `json:"tenant_id"`
	State       WorkflowState              `json:"state"`
	CreatedAt   time.Time                  `json:"created_at"`
	UpdatedAt   time.Time                  `json:"updated_at"`
	CompletedAt *time.Time                 `json:"completed_at,omitempty"`
	NodeJobs    map[string]model.JobID     `json:"node_jobs"`
	Outcomes    map[string]dag.NodeOutcome `json:"outcomes"`
	Plan        *dag.ExecutionPlan         `json:"plan"`
}

// Clone returns a deep copy of WorkflowRun safe for external inspection.
func (r *WorkflowRun) Clone() *WorkflowRun {
	if r == nil {
		return nil
	}
	cp := *r
	if r.CompletedAt != nil {
		t := *r.CompletedAt
		cp.CompletedAt = &t
	}
	cp.NodeJobs = make(map[string]model.JobID, len(r.NodeJobs))
	for k, v := range r.NodeJobs {
		cp.NodeJobs[k] = v
	}
	cp.Outcomes = make(map[string]dag.NodeOutcome, len(r.Outcomes))
	for k, v := range r.Outcomes {
		outCopy := v
		if v.Vars != nil {
			outCopy.Vars = make(map[string]any, len(v.Vars))
			for vk, vv := range v.Vars {
				outCopy.Vars[vk] = vv
			}
		}
		cp.Outcomes[k] = outCopy
	}
	return &cp
}

type managedWorkflow struct {
	graph *dag.WorkflowDAG
	run   *WorkflowRun
}

// WorkflowRunner bridges dag.WorkflowDAG planning with Orchestrator job execution,
// advancing waves dynamically as upstream nodes settle and evaluating conditional edges.
type WorkflowRunner struct {
	mu      sync.Mutex
	orch    *Orchestrator
	limits  dag.ValidationLimits
	runs    map[model.WorkflowID]*managedWorkflow
	jobToWF map[model.JobID]workflowNodeRef
}

type workflowNodeRef struct {
	workflowID model.WorkflowID
	nodeKey    string
}

// NewWorkflowRunner creates a WorkflowRunner backed by orch and validation limits.
func NewWorkflowRunner(orch *Orchestrator, limits dag.ValidationLimits) *WorkflowRunner {
	if limits.MaxNodes <= 0 {
		limits = dag.DefaultValidationLimits()
	}
	return &WorkflowRunner{
		orch:    orch,
		limits:  limits,
		runs:    make(map[model.WorkflowID]*managedWorkflow),
		jobToWF: make(map[model.JobID]workflowNodeRef),
	}
}

// StartWorkflow validates g, computes its ExecutionPlan, and submits all initially ready root nodes.
func (wr *WorkflowRunner) StartWorkflow(ctx context.Context, g *dag.WorkflowDAG) (*WorkflowRun, error) {
	if g == nil {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "workflow dag is required")
	}
	if g.ID == "" || g.TenantID == "" {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "workflow id and tenant_id are required")
	}
	if _, err := dag.Validate(g, wr.limits); err != nil {
		return nil, err
	}
	plan, err := dag.BuildPlan(g)
	if err != nil {
		return nil, err
	}

	now := wr.orch.clock.Now()
	wr.mu.Lock()
	if _, exists := wr.runs[g.ID]; exists {
		wr.mu.Unlock()
		return nil, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("workflow %s already exists", g.ID))
	}

	mw := &managedWorkflow{
		graph: g.Clone(),
		run: &WorkflowRun{
			ID:        g.ID,
			TenantID:  g.TenantID,
			State:     WorkflowRunning,
			CreatedAt: now,
			UpdatedAt: now,
			NodeJobs:  make(map[string]model.JobID),
			Outcomes:  make(map[string]dag.NodeOutcome),
			Plan:      plan,
		},
	}
	wr.runs[g.ID] = mw
	wr.mu.Unlock()

	if err := wr.advanceWorkflow(ctx, g.ID); err != nil {
		return nil, err
	}
	return wr.GetWorkflow(g.ID)
}

// SyncJobOutcome updates workflow progression when a job associated with a DAG node reaches a terminal state.
func (wr *WorkflowRunner) SyncJobOutcome(ctx context.Context, jobID model.JobID, vars map[string]any) (*WorkflowRun, error) {
	rec, err := wr.orch.GetJob(jobID)
	if err != nil {
		return nil, err
	}
	if !rec.State.IsTerminal() {
		return nil, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("job %s is not terminal (%s)", jobID, rec.State))
	}

	wr.mu.Lock()
	ref, ok := wr.jobToWF[jobID]
	if !ok {
		wr.mu.Unlock()
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("job %s is not tracked by any workflow", jobID))
	}
	mw := wr.runs[ref.workflowID]
	if mw == nil {
		wr.mu.Unlock()
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("workflow %s not found", ref.workflowID))
	}

	mergedVars := make(map[string]any, len(rec.Output)+len(vars))
	for k, v := range rec.Output {
		mergedVars[k] = v
	}
	for k, v := range vars {
		mergedVars[k] = v
	}
	retries := 0
	if rec.Attempt > 1 {
		retries = rec.Attempt - 1
	}
	mw.run.Outcomes[ref.nodeKey] = dag.NodeOutcome{
		State:   rec.State,
		Retries: retries,
		Vars:    mergedVars,
	}
	mw.run.UpdatedAt = wr.orch.clock.Now()
	wr.mu.Unlock()

	if err := wr.advanceWorkflow(ctx, ref.workflowID); err != nil {
		return nil, err
	}
	return wr.GetWorkflow(ref.workflowID)
}

func (wr *WorkflowRunner) advanceWorkflow(ctx context.Context, wfID model.WorkflowID) error {
	for {
		wr.mu.Lock()
		mw, ok := wr.runs[wfID]
		if !ok {
			wr.mu.Unlock()
			return model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("workflow %s not found", wfID))
		}
		if mw.run.State != WorkflowRunning {
			wr.mu.Unlock()
			return nil
		}

		// Snapshot currently submitted + settled nodes for NextReadyNodes evaluation.
		evalOutcomes := make(map[string]dag.NodeOutcome, len(mw.run.Outcomes)+len(mw.run.NodeJobs))
		for k, out := range mw.run.Outcomes {
			evalOutcomes[k] = out
		}
		for nodeKey := range mw.run.NodeJobs {
			if _, settled := evalOutcomes[nodeKey]; !settled {
				evalOutcomes[nodeKey] = dag.NodeOutcome{State: model.JobStateQueued}
			}
		}

		ready, skipped, err := dag.NextReadyNodes(mw.graph, evalOutcomes)
		if err != nil {
			wr.mu.Unlock()
			return err
		}

		madeProgress := false
		for _, sk := range skipped {
			if _, exists := mw.run.Outcomes[sk]; !exists {
				mw.run.Outcomes[sk] = dag.NodeOutcome{Skipped: true}
				madeProgress = true
			}
		}

		var toSubmit []model.JobSpec
		for _, nodeKey := range ready {
			if _, already := mw.run.NodeJobs[nodeKey]; already {
				continue
			}
			spec, _ := mw.graph.Node(nodeKey)
			jobID := model.JobID(fmt.Sprintf("%s::%s", wfID, nodeKey))
			mw.run.NodeJobs[nodeKey] = jobID
			wr.jobToWF[jobID] = workflowNodeRef{workflowID: wfID, nodeKey: nodeKey}
			toSubmit = append(toSubmit, model.JobSpec{
				ID:             jobID,
				TenantID:       mw.run.TenantID,
				WorkflowID:     wfID,
				NodeKey:        nodeKey,
				Priority:       spec.Priority,
				Labels:         spec.Labels,
				CostUnits:      spec.CostUnits,
				Timeout:        spec.Timeout,
				IdempotencyKey: spec.IdempotencyKey,
			})
			madeProgress = true
		}

		if len(mw.run.Outcomes) == len(mw.graph.NodeKeys()) {
			wr.finalizeWorkflowLocked(mw)
			wr.mu.Unlock()
			return nil
		}
		wr.mu.Unlock()

		for _, jobSpec := range toSubmit {
			if _, err := wr.orch.SubmitJob(ctx, jobSpec); err != nil {
				wr.mu.Lock()
				delete(mw.run.NodeJobs, jobSpec.NodeKey)
				delete(wr.jobToWF, jobSpec.ID)
				wr.mu.Unlock()
				return err
			}
		}

		if !madeProgress || len(skipped) == 0 {
			return nil
		}
	}
}

func (wr *WorkflowRunner) finalizeWorkflowLocked(mw *managedWorkflow) {
	now := wr.orch.clock.Now()
	anyFailed := false
	anyCancelled := false
	for _, out := range mw.run.Outcomes {
		if out.Skipped {
			continue
		}
		switch out.State {
		case model.JobStateDeadLettered, model.JobStateFailed:
			anyFailed = true
		case model.JobStateCancelled:
			anyCancelled = true
		}
	}
	switch {
	case anyFailed:
		mw.run.State = WorkflowFailed
	case anyCancelled:
		mw.run.State = WorkflowCancelled
	default:
		mw.run.State = WorkflowSucceeded
	}
	mw.run.UpdatedAt = now
	mw.run.CompletedAt = &now
}

// CancelWorkflow cancels all non-terminal jobs belonging to wfID and marks the workflow Cancelled.
func (wr *WorkflowRunner) CancelWorkflow(ctx context.Context, wfID model.WorkflowID, reason string) (*WorkflowRun, error) {
	wr.mu.Lock()
	mw, ok := wr.runs[wfID]
	if !ok {
		wr.mu.Unlock()
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("workflow %s not found", wfID))
	}
	var activeJobs []model.JobID
	for nodeKey, jobID := range mw.run.NodeJobs {
		if _, settled := mw.run.Outcomes[nodeKey]; !settled {
			activeJobs = append(activeJobs, jobID)
		}
	}
	wr.mu.Unlock()

	for _, jid := range activeJobs {
		_, _ = wr.orch.CancelJob(ctx, jid, reason)
	}

	wr.mu.Lock()
	defer wr.mu.Unlock()
	now := wr.orch.clock.Now()
	mw.run.State = WorkflowCancelled
	mw.run.UpdatedAt = now
	mw.run.CompletedAt = &now
	return mw.run.Clone(), nil
}

// GetWorkflow returns a cloned snapshot of a WorkflowRun by ID.
func (wr *WorkflowRunner) GetWorkflow(wfID model.WorkflowID) (*WorkflowRun, error) {
	wr.mu.Lock()
	defer wr.mu.Unlock()
	mw, ok := wr.runs[wfID]
	if !ok {
		return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("workflow %s not found", wfID))
	}
	return mw.run.Clone(), nil
}

// ListWorkflows returns all workflow runs sorted by WorkflowID.
func (wr *WorkflowRunner) ListWorkflows() []*WorkflowRun {
	wr.mu.Lock()
	defer wr.mu.Unlock()
	out := make([]*WorkflowRun, 0, len(wr.runs))
	for _, mw := range wr.runs {
		out = append(out, mw.run.Clone())
	}
	sort.Slice(out, func(i, j int) bool {
		return out[i].ID < out[j].ID
	})
	return out
}
""",
    'internal/wal/compactor.go': r"""package wal

import (
	"encoding/json"
	"fmt"
	"sort"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

// CompactedJobState captures the latest collapsed WAL state for a single job.
type CompactedJobState struct {
	JobID         model.JobID    `json:"job_id"`
	TenantID      model.TenantID `json:"tenant_id"`
	LastOp        OpType         `json:"last_op"`
	LastLSN       uint64         `json:"last_lsn"`
	MaxFenceToken uint64         `json:"max_fence_token"`
	SpecPayload   []byte         `json:"spec_payload,omitempty"`
	LastPayload   []byte         `json:"last_payload,omitempty"`
}

// CheckpointSnapshot is the serialized payload stored inside an OpSnapshotCheckpoint WAL record.
type CheckpointSnapshot struct {
	CreatedAt     time.Time           `json:"created_at"`
	UpToSegmentID int                 `json:"up_to_segment_id"`
	MaxFenceToken uint64              `json:"max_fence_token"`
	Jobs          []CompactedJobState `json:"jobs"`
}

// CompactionSummary reports metrics from a completed WAL compaction run.
type CompactionSummary struct {
	SegmentsCompacted int    `json:"segments_compacted"`
	RecordsRead       int    `json:"records_read"`
	RecordsKept       int    `json:"records_kept"`
	MaxFenceToken     uint64 `json:"max_fence_token"`
	CheckpointLSN     uint64 `json:"checkpoint_lsn"`
	BytesReclaimed    int64  `json:"bytes_reclaimed"`
}

// Compactor collapses historical sealed WAL segments into a compact checkpoint record.
type Compactor struct {
	nowFn func() time.Time
}

// NewCompactor constructs a Compactor with an optional timestamp provider.
func NewCompactor(nowFn func() time.Time) *Compactor {
	if nowFn == nil {
		nowFn = func() time.Time { return time.Now().UTC() }
	}
	return &Compactor{nowFn: nowFn}
}

// Compact merges sealed segments with ID <= maxSealedSegmentID into a single checkpoint record
// appended to w, then prunes the compacted sealed segments from disk.
func (c *Compactor) Compact(w *WAL, maxSealedSegmentID int) (*CompactionSummary, error) {
	if w == nil {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "wal must not be nil")
	}

	sealed := w.SealedSegments()
	var targetIDs []int
	for _, st := range sealed {
		if maxSealedSegmentID <= 0 || st.ID <= maxSealedSegmentID {
			targetIDs = append(targetIDs, st.ID)
		}
	}
	if len(targetIDs) == 0 {
		return &CompactionSummary{}, nil
	}
	sort.Ints(targetIDs)

	states := make(map[model.JobID]*CompactedJobState)
	recordsRead := 0

	for _, segID := range targetIDs {
		recs, err := w.ReadSegmentRecords(segID)
		if err != nil {
			return nil, fmt.Errorf("read sealed segment %d for compaction: %w", segID, err)
		}
		for _, rec := range recs {
			recordsRead++
			if rec.Op == OpSnapshotCheckpoint {
				if err := c.mergeCheckpoint(states, rec); err != nil {
					return nil, err
				}
				continue
			}
			if rec.JobID == "" {
				continue
			}
			c.applyRecord(states, rec)
		}
	}

	jobs := make([]CompactedJobState, 0, len(states))
	var globalMaxFence uint64
	for _, st := range states {
		if st.MaxFenceToken > globalMaxFence {
			globalMaxFence = st.MaxFenceToken
		}
		jobs = append(jobs, *st)
	}
	sort.Slice(jobs, func(i, j int) bool {
		return jobs[i].JobID < jobs[j].JobID
	})

	highestSegID := targetIDs[len(targetIDs)-1]
	snap := CheckpointSnapshot{
		CreatedAt:     c.nowFn(),
		UpToSegmentID: highestSegID,
		MaxFenceToken: globalMaxFence,
		Jobs:          jobs,
	}
	payload, err := json.Marshal(snap)
	if err != nil {
		return nil, fmt.Errorf("marshal compaction checkpoint: %w", err)
	}

	checkpointRec := Record{
		Op:         OpSnapshotCheckpoint,
		Timestamp:  c.nowFn().UnixNano(),
		FenceToken: 0,
		Payload:    payload,
	}
	checkpointLSN, err := w.Append(checkpointRec)
	if err != nil {
		return nil, fmt.Errorf("append compaction checkpoint: %w", err)
	}

	removed, reclaimed, err := w.PruneSealedUpTo(highestSegID)
	if err != nil {
		return nil, fmt.Errorf("prune compacted segments: %w", err)
	}

	return &CompactionSummary{
		SegmentsCompacted: removed,
		RecordsRead:       recordsRead,
		RecordsKept:       len(jobs),
		MaxFenceToken:     globalMaxFence,
		CheckpointLSN:     checkpointLSN,
		BytesReclaimed:    reclaimed,
	}, nil
}

func (c *Compactor) mergeCheckpoint(states map[model.JobID]*CompactedJobState, rec Record) error {
	var snap CheckpointSnapshot
	if err := json.Unmarshal(rec.Payload, &snap); err != nil {
		return model.WrapError(model.CodeCorruptWAL, model.ErrCorruptWAL, fmt.Sprintf("decode checkpoint payload: %v", err))
	}
	for _, job := range snap.Jobs {
		existing, ok := states[job.JobID]
		if !ok {
			cp := job
			states[job.JobID] = &cp
			continue
		}
		if job.LastLSN >= existing.LastLSN {
			specPayload := existing.SpecPayload
			if len(job.SpecPayload) > 0 {
				specPayload = job.SpecPayload
			}
			cp := job
			cp.SpecPayload = specPayload
			states[job.JobID] = &cp
		}
	}
	return nil
}

func (c *Compactor) applyRecord(states map[model.JobID]*CompactedJobState, rec Record) {
	existing, ok := states[rec.JobID]
	if !ok {
		st := &CompactedJobState{
			JobID:         rec.JobID,
			TenantID:      rec.TenantID,
			LastOp:        rec.Op,
			LastLSN:       rec.LSN,
			MaxFenceToken: rec.FenceToken,
			LastPayload:   append([]byte(nil), rec.Payload...),
		}
		if rec.Op == OpJobSubmitted {
			st.SpecPayload = append([]byte(nil), rec.Payload...)
		}
		states[rec.JobID] = st
		return
	}

	existing.LastOp = rec.Op
	existing.LastLSN = rec.LSN
	if rec.TenantID != "" {
		existing.TenantID = rec.TenantID
	}
	if rec.Op == OpJobSubmitted && len(rec.Payload) > 0 {
		existing.SpecPayload = append([]byte(nil), rec.Payload...)
	}
	existing.MaxFenceToken = rec.FenceToken
	if len(rec.Payload) > 0 {
		existing.LastPayload = append([]byte(nil), rec.Payload...)
	}
}

// DecodeCheckpointSnapshot decodes the payload of an OpSnapshotCheckpoint WAL record.
func DecodeCheckpointSnapshot(payload []byte) (CheckpointSnapshot, error) {
	var snap CheckpointSnapshot
	if err := json.Unmarshal(payload, &snap); err != nil {
		return CheckpointSnapshot{}, model.WrapError(model.CodeCorruptWAL, model.ErrCorruptWAL, fmt.Sprintf("decode checkpoint snapshot: %v", err))
	}
	return snap, nil
}
""",
    'internal/wal/log.go': r"""package wal

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"

	"github.com/chronoflow/engine/internal/model"
)

const defaultMaxSegmentBytes = 64 * 1024

// Options configures WAL storage directory, segment rollover size, and durability policy.
type Options struct {
	Dir             string
	MaxSegmentBytes int64
	SyncOnWrite     bool
}

// WAL manages an ordered sequence of append-only segments with monotonic LSN assignment.
type WAL struct {
	mu              sync.Mutex
	dir             string
	maxSegmentBytes int64
	syncOnWrite     bool
	segments        []*Segment
	active          *Segment
	nextLSN         uint64
	closed          bool
}

// Open initializes or recovers a segmented WAL rooted at opts.Dir.
func Open(opts Options) (*WAL, error) {
	if strings.TrimSpace(opts.Dir) == "" {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "wal directory is required")
	}
	if opts.MaxSegmentBytes <= 0 {
		opts.MaxSegmentBytes = defaultMaxSegmentBytes
	}
	if err := os.MkdirAll(opts.Dir, 0o755); err != nil {
		return nil, fmt.Errorf("create wal dir: %w", err)
	}

	segmentIDs, err := discoverSegmentIDs(opts.Dir)
	if err != nil {
		return nil, err
	}

	w := &WAL{
		dir:             opts.Dir,
		maxSegmentBytes: opts.MaxSegmentBytes,
		syncOnWrite:     opts.SyncOnWrite,
		nextLSN:         1,
	}

	if len(segmentIDs) == 0 {
		seg, err := OpenSegment(opts.Dir, 1, opts.SyncOnWrite)
		if err != nil {
			return nil, err
		}
		w.segments = []*Segment{seg}
		w.active = seg
		return w, nil
	}

	for i, segID := range segmentIDs {
		seg, err := OpenSegment(opts.Dir, segID, opts.SyncOnWrite)
		if err != nil {
			_ = w.Close()
			return nil, err
		}
		if i < len(segmentIDs)-1 {
			if err := seg.Seal(); err != nil {
				_ = w.Close()
				return nil, err
			}
		}
		stats := seg.Stats()
		if stats.MaxLSN >= w.nextLSN {
			w.nextLSN = stats.MaxLSN + 1
		}
		w.segments = append(w.segments, seg)
	}
	w.active = w.segments[len(w.segments)-1]
	return w, nil
}

func discoverSegmentIDs(dir string) ([]int, error) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, fmt.Errorf("read wal dir: %w", err)
	}

	var names []string
	for _, entry := range entries {
		if entry.IsDir() {
			continue
		}
		name := entry.Name()
		if strings.HasPrefix(name, "seg-") && strings.HasSuffix(name, ".wal") {
			names = append(names, name)
		}
	}
	sort.Strings(names)

	ids := make([]int, 0, len(names))
	for _, name := range names {
		idStr := strings.TrimSuffix(strings.TrimPrefix(name, "seg-"), ".wal")
		id, err := strconv.Atoi(idStr)
		if err != nil || id < 1 {
			continue
		}
		ids = append(ids, id)
	}
	return ids, nil
}

// Append assigns the next monotonic LSN to rec, persists it, and rotates segments when needed.
func (w *WAL) Append(rec Record) (uint64, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return 0, model.WrapError(model.CodeConflict, model.ErrConflict, "wal is closed")
	}

	if err := w.maybeRotateLocked(); err != nil {
		return 0, err
	}

	rec.LSN = w.nextLSN
	if _, err := w.active.Append(rec); err != nil {
		return 0, err
	}
	w.nextLSN++
	return rec.LSN, nil
}

// AppendBatch atomically assigns consecutive LSNs and appends all records in order.
func (w *WAL) AppendBatch(recs []Record) (uint64, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return 0, model.WrapError(model.CodeConflict, model.ErrConflict, "wal is closed")
	}
	if len(recs) == 0 {
		return w.nextLSN - 1, nil
	}

	var lastLSN uint64
	for i := range recs {
		if err := w.maybeRotateLocked(); err != nil {
			return lastLSN, err
		}
		rec := recs[i]
		rec.LSN = w.nextLSN
		if _, err := w.active.Append(rec); err != nil {
			return lastLSN, err
		}
		lastLSN = rec.LSN
		w.nextLSN++
	}
	return lastLSN, nil
}

func (w *WAL) maybeRotateLocked() error {
	if w.active == nil {
		return model.WrapError(model.CodeInternal, errors.New("no active wal segment"), "missing active segment")
	}
	if w.active.Stats().SizeBytes < w.maxSegmentBytes {
		return nil
	}
	return w.rotateLocked()
}

// Rotate seals the current active segment and opens a new numbered segment file.
func (w *WAL) Rotate() (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return 0, model.WrapError(model.CodeConflict, model.ErrConflict, "wal is closed")
	}
	if err := w.rotateLocked(); err != nil {
		return 0, err
	}
	return w.active.ID(), nil
}

func (w *WAL) rotateLocked() error {
	if err := w.active.Seal(); err != nil {
		return err
	}
	nextID := w.active.ID() + 1
	nextSeg, err := OpenSegment(w.dir, nextID, w.syncOnWrite)
	if err != nil {
		return err
	}
	w.segments = append(w.segments, nextSeg)
	w.active = nextSeg
	return nil
}

// Replay streams all persisted records with LSN >= fromLSN in segment order.
func (w *WAL) Replay(fromLSN uint64, fn func(Record) error) error {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return model.WrapError(model.CodeConflict, model.ErrConflict, "wal is closed")
	}

	for _, seg := range w.segments {
		stats := seg.Stats()
		if fromLSN > 0 && stats.MaxLSN > 0 && stats.MaxLSN < fromLSN {
			continue
		}
		_, err := seg.Scan(fromLSN, fn)
		if err != nil {
			return err
		}
	}
	return nil
}

// Segments returns diagnostic metadata for all segments currently tracked by the WAL.
func (w *WAL) Segments() []SegmentStats {
	w.mu.Lock()
	defer w.mu.Unlock()
	out := make([]SegmentStats, len(w.segments))
	for i, seg := range w.segments {
		out[i] = seg.Stats()
	}
	return out
}

// SealedSegments returns metadata for all sealed (non-active) segments.
func (w *WAL) SealedSegments() []SegmentStats {
	w.mu.Lock()
	defer w.mu.Unlock()
	var out []SegmentStats
	for _, seg := range w.segments {
		st := seg.Stats()
		if st.Sealed {
			out = append(out, st)
		}
	}
	return out
}

// LastLSN returns the highest assigned LSN (0 if empty).
func (w *WAL) LastLSN() uint64 {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.nextLSN <= 1 {
		return 0
	}
	return w.nextLSN - 1
}

// Dir returns the WAL storage directory path.
func (w *WAL) Dir() string {
	return w.dir
}

// PruneSealedUpTo closes and deletes sealed segments with ID <= maxSegmentID.
func (w *WAL) PruneSealedUpTo(maxSegmentID int) (int, int64, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return 0, 0, model.WrapError(model.CodeConflict, model.ErrConflict, "wal is closed")
	}

	var kept []*Segment
	removed := 0
	var reclaimed int64

	for _, seg := range w.segments {
		st := seg.Stats()
		if seg != w.active && st.Sealed && st.ID <= maxSegmentID {
			if err := seg.Close(); err != nil {
				return removed, reclaimed, err
			}
			if err := os.Remove(seg.Path()); err != nil && !errors.Is(err, os.ErrNotExist) {
				return removed, reclaimed, err
			}
			removed++
			reclaimed += st.SizeBytes
			continue
		}
		kept = append(kept, seg)
	}
	w.segments = kept
	return removed, reclaimed, nil
}

// ReadSegmentRecords reads all valid records from a specific segment ID without modifying WAL state.
func (w *WAL) ReadSegmentRecords(segmentID int) ([]Record, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return nil, model.WrapError(model.CodeConflict, model.ErrConflict, "wal is closed")
	}
	for _, seg := range w.segments {
		if seg.ID() == segmentID {
			var recs []Record
			_, err := seg.Scan(0, func(rec Record) error {
				recs = append(recs, rec.Clone())
				return nil
			})
			return recs, err
		}
	}
	return nil, model.WrapError(model.CodeNotFound, model.ErrNotFound, fmt.Sprintf("segment %d not found", segmentID))
}

// Sync flushes the active segment to persistent storage.
func (w *WAL) Sync() error {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed || w.active == nil {
		return nil
	}
	return w.active.Sync()
}

// Close closes all open WAL segment handles.
func (w *WAL) Close() error {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return nil
	}
	w.closed = true
	var firstErr error
	for _, seg := range w.segments {
		if err := seg.Close(); err != nil && firstErr == nil {
			firstErr = err
		}
	}
	return firstErr
}

// SegmentPath returns the full path for a segment ID within this WAL directory.
func (w *WAL) SegmentPath(id int) string {
	return filepath.Join(w.dir, SegmentFileName(id))
}
""",
    'internal/wal/record.go': r"""package wal

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"hash/crc32"
	"io"

	"github.com/chronoflow/engine/internal/model"
)

const (
	walFrameMagic    uint32 = 0x4346574C // "CFWL"
	walFrameVersion  uint16 = 1
	frameHeaderSize         = 4 + 2 + 8 + 1 + 8 + 8 + 2 + 2 + 4 // 39 bytes
	frameFooterSize         = 4                                 // CRC32
	maxJobIDBytes           = 512
	maxTenantIDBytes        = 512
	maxPayloadBytes         = 4 << 20 // 4 MiB
)

// OpType identifies the durable state mutation recorded by a WAL entry.
type OpType uint8

const (
	OpJobSubmitted       OpType = 1
	OpLeaseAcquired      OpType = 2
	OpJobCompleted       OpType = 3
	OpJobFailed          OpType = 4
	OpJobCancelled       OpType = 5
	OpJobDeadLettered    OpType = 6
	OpSnapshotCheckpoint OpType = 7
)

// String returns a human-readable name for the WAL operation type.
func (o OpType) String() string {
	switch o {
	case OpJobSubmitted:
		return "JOB_SUBMITTED"
	case OpLeaseAcquired:
		return "LEASE_ACQUIRED"
	case OpJobCompleted:
		return "JOB_COMPLETED"
	case OpJobFailed:
		return "JOB_FAILED"
	case OpJobCancelled:
		return "JOB_CANCELLED"
	case OpJobDeadLettered:
		return "JOB_DEAD_LETTERED"
	case OpSnapshotCheckpoint:
		return "SNAPSHOT_CHECKPOINT"
	default:
		return fmt.Sprintf("UNKNOWN_OP(%d)", uint8(o))
	}
}

// Valid reports whether the operation type is recognized.
func (o OpType) Valid() bool {
	return o >= OpJobSubmitted && o <= OpSnapshotCheckpoint
}

// Record represents a single immutable entry persisted in the write-ahead log.
type Record struct {
	LSN        uint64         `json:"lsn"`
	Op         OpType         `json:"op"`
	Timestamp  int64          `json:"timestamp_ns"`
	JobID      model.JobID    `json:"job_id,omitempty"`
	TenantID   model.TenantID `json:"tenant_id,omitempty"`
	FenceToken uint64         `json:"fence_token,omitempty"`
	Payload    []byte         `json:"payload,omitempty"`
}

// Clone returns an independent copy of Record including its payload slice.
func (r Record) Clone() Record {
	cp := r
	if r.Payload != nil {
		cp.Payload = make([]byte, len(r.Payload))
		copy(cp.Payload, r.Payload)
	}
	return cp
}

// EncodeFrame serializes a Record into a CRC32-verified binary WAL frame.
func EncodeFrame(rec Record) ([]byte, error) {
	if !rec.Op.Valid() {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, fmt.Sprintf("invalid wal op %d", rec.Op))
	}
	if len(rec.JobID) > maxJobIDBytes {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "wal job_id exceeds max length")
	}
	if len(rec.TenantID) > maxTenantIDBytes {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "wal tenant_id exceeds max length")
	}
	if len(rec.Payload) > maxPayloadBytes {
		return nil, model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "wal payload exceeds max size")
	}

	totalLen := frameHeaderSize + len(rec.JobID) + len(rec.TenantID) + len(rec.Payload) + frameFooterSize
	buf := make([]byte, totalLen)

	pos := 0
	binary.BigEndian.PutUint32(buf[pos:pos+4], walFrameMagic)
	pos += 4
	binary.BigEndian.PutUint16(buf[pos:pos+2], walFrameVersion)
	pos += 2
	binary.BigEndian.PutUint64(buf[pos:pos+8], rec.LSN)
	pos += 8
	buf[pos] = byte(rec.Op)
	pos++
	binary.BigEndian.PutUint64(buf[pos:pos+8], uint64(rec.Timestamp))
	pos += 8
	binary.BigEndian.PutUint64(buf[pos:pos+8], rec.FenceToken)
	pos += 8
	binary.BigEndian.PutUint16(buf[pos:pos+2], uint16(len(rec.JobID)))
	pos += 2
	binary.BigEndian.PutUint16(buf[pos:pos+2], uint16(len(rec.TenantID)))
	pos += 2
	binary.BigEndian.PutUint32(buf[pos:pos+4], uint32(len(rec.Payload)))
	pos += 4

	copy(buf[pos:], rec.JobID)
	pos += len(rec.JobID)
	copy(buf[pos:], rec.TenantID)
	pos += len(rec.TenantID)
	copy(buf[pos:], rec.Payload)
	pos += len(rec.Payload)

	checksum := crc32.ChecksumIEEE(buf[:pos])
	binary.BigEndian.PutUint32(buf[pos:pos+4], checksum)
	return buf, nil
}

// DecodeFrame reads and verifies the next WAL frame from r.
// Returns (rec, bytesConsumed, err). Clean EOF at frame boundary returns io.EOF.
// A partial frame returns model.ErrTruncatedRecord; invalid magic/version/CRC returns model.ErrCorruptWAL.
func DecodeFrame(r io.Reader) (Record, int64, error) {
	header := make([]byte, frameHeaderSize)
	n, err := io.ReadFull(r, header)
	if err != nil {
		if errors.Is(err, io.EOF) && n == 0 {
			return Record{}, 0, io.EOF
		}
		if errors.Is(err, io.ErrUnexpectedEOF) || errors.Is(err, io.EOF) {
			return Record{}, int64(n), model.WrapError(model.CodeTruncatedWAL, model.ErrTruncatedRecord, "truncated wal frame header")
		}
		return Record{}, int64(n), err
	}

	magic := binary.BigEndian.Uint32(header[0:4])
	if magic != walFrameMagic {
		return Record{}, int64(n), model.WrapError(model.CodeCorruptWAL, model.ErrCorruptWAL, fmt.Sprintf("invalid wal frame magic 0x%08x", magic))
	}
	ver := binary.BigEndian.Uint16(header[4:6])
	if ver != walFrameVersion {
		return Record{}, int64(n), model.WrapError(model.CodeCorruptWAL, model.ErrCorruptWAL, fmt.Sprintf("unsupported wal frame version %d", ver))
	}

	lsn := binary.BigEndian.Uint64(header[6:14])
	op := OpType(header[14])
	if !op.Valid() {
		return Record{}, int64(n), model.WrapError(model.CodeCorruptWAL, model.ErrCorruptWAL, fmt.Sprintf("invalid wal op %d", op))
	}
	ts := int64(binary.BigEndian.Uint64(header[15:23]))
	fence := binary.BigEndian.Uint64(header[23:31])
	jobLen := int(binary.BigEndian.Uint16(header[31:33]))
	tenantLen := int(binary.BigEndian.Uint16(header[33:35]))
	payloadLen := int(binary.BigEndian.Uint32(header[35:39]))

	if jobLen > maxJobIDBytes || tenantLen > maxTenantIDBytes || payloadLen > maxPayloadBytes {
		return Record{}, int64(n), model.WrapError(model.CodeCorruptWAL, model.ErrCorruptWAL, "wal frame field length exceeds bounds")
	}

	bodyAndCRC := make([]byte, jobLen+tenantLen+payloadLen+frameFooterSize)
	m, err := io.ReadFull(r, bodyAndCRC)
	consumed := int64(n + m)
	if err != nil {
		if errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) {
			return Record{}, consumed, model.WrapError(model.CodeTruncatedWAL, model.ErrTruncatedRecord, "truncated wal frame body")
		}
		return Record{}, consumed, err
	}

	crcOffset := jobLen + tenantLen + payloadLen
	expectedCRC := binary.BigEndian.Uint32(bodyAndCRC[crcOffset:])

	hasher := crc32.NewIEEE()
	_, _ = hasher.Write(header)
	_, _ = hasher.Write(bodyAndCRC[:crcOffset])
	actualCRC := hasher.Sum32()
	if actualCRC != expectedCRC {
		return Record{}, consumed, model.WrapError(
			model.CodeCorruptWAL,
			model.ErrCorruptWAL,
			fmt.Sprintf("wal crc mismatch at lsn %d: got 0x%08x want 0x%08x", lsn, actualCRC, expectedCRC),
		)
	}

	pos := 0
	jobID := model.JobID(bodyAndCRC[pos : pos+jobLen])
	pos += jobLen
	tenantID := model.TenantID(bodyAndCRC[pos : pos+tenantLen])
	pos += tenantLen
	var payload []byte
	if payloadLen > 0 {
		payload = make([]byte, payloadLen)
		copy(payload, bodyAndCRC[pos:pos+payloadLen])
	}

	return Record{
		LSN:        lsn,
		Op:         op,
		Timestamp:  ts,
		JobID:      jobID,
		TenantID:   tenantID,
		FenceToken: fence,
		Payload:    payload,
	}, consumed, nil
}

// DecodeAllFrames decodes all sequential frames from raw bytes for diagnostics and unit validation.
func DecodeAllFrames(data []byte) ([]Record, error) {
	r := bytes.NewReader(data)
	var out []Record
	for {
		rec, _, err := DecodeFrame(r)
		if errors.Is(err, io.EOF) {
			return out, nil
		}
		if err != nil {
			return out, err
		}
		out = append(out, rec)
	}
}
""",
    'internal/wal/segment.go': r"""package wal

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"sync"

	"github.com/chronoflow/engine/internal/model"
)

const sparseIndexStride = 16

type sparseIndexEntry struct {
	lsn    uint64
	offset int64
}

// SegmentStats summarizes on-disk size and LSN coverage of a single WAL segment.
type SegmentStats struct {
	ID          int    `json:"id"`
	Path        string `json:"path"`
	SizeBytes   int64  `json:"size_bytes"`
	RecordCount int    `json:"record_count"`
	MinLSN      uint64 `json:"min_lsn"`
	MaxLSN      uint64 `json:"max_lsn"`
	Sealed      bool   `json:"sealed"`
}

// Segment represents a single append-only WAL file backed by an OS file handle
// with a sparse in-memory LSN-to-offset seek index.
type Segment struct {
	mu          sync.Mutex
	id          int
	path        string
	file        *os.File
	size        int64
	recordCount int
	minLSN      uint64
	maxLSN      uint64
	sealed      bool
	syncOnWrite bool
	index       []sparseIndexEntry
}

// SegmentFileName formats the canonical filename for a segment ID.
func SegmentFileName(id int) string {
	return fmt.Sprintf("seg-%d.wal", id)
}

// OpenSegment opens or creates a WAL segment file and indexes existing valid records.
func OpenSegment(dir string, id int, syncOnWrite bool) (*Segment, error) {
	path := filepath.Join(dir, SegmentFileName(id))
	f, err := os.OpenFile(path, os.O_CREATE|os.O_RDWR, 0o644)
	if err != nil {
		return nil, fmt.Errorf("open wal segment %s: %w", path, err)
	}
	info, err := f.Stat()
	if err != nil {
		_ = f.Close()
		return nil, fmt.Errorf("stat wal segment %s: %w", path, err)
	}

	seg := &Segment{
		id:          id,
		path:        path,
		file:        f,
		size:        info.Size(),
		syncOnWrite: syncOnWrite,
	}
	if err := seg.buildIndexLocked(); err != nil && !errors.Is(err, model.ErrTruncatedRecord) && !errors.Is(err, model.ErrCorruptWAL) {
		_ = f.Close()
		return nil, err
	}
	return seg, nil
}

func (s *Segment) buildIndexLocked() error {
	s.index = nil
	s.recordCount = 0
	s.minLSN = 0
	s.maxLSN = 0

	if _, err := s.file.Seek(0, io.SeekStart); err != nil {
		return err
	}
	reader := bufio.NewReader(s.file)
	var offset int64
	for {
		rec, n, err := DecodeFrame(reader)
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			return err
		}
		if s.recordCount%sparseIndexStride == 0 {
			s.index = append(s.index, sparseIndexEntry{lsn: rec.LSN, offset: offset})
		}
		if s.minLSN == 0 || rec.LSN < s.minLSN {
			s.minLSN = rec.LSN
		}
		if rec.LSN > s.maxLSN {
			s.maxLSN = rec.LSN
		}
		s.recordCount++
		offset += n
	}
	_, err := s.file.Seek(0, io.SeekEnd)
	return err
}

// Append writes a single WAL record to the tail of the segment.
func (s *Segment) Append(rec Record) (int64, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.sealed {
		return 0, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("segment %d is sealed", s.id))
	}
	if s.file == nil {
		return 0, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("segment %d is closed", s.id))
	}

	frame, err := EncodeFrame(rec)
	if err != nil {
		return 0, err
	}
	offset := s.size
	if _, err := s.file.Seek(offset, io.SeekStart); err != nil {
		return 0, fmt.Errorf("seek segment %d: %w", s.id, err)
	}
	if _, err := s.file.Write(frame); err != nil {
		return 0, fmt.Errorf("write segment %d: %w", s.id, err)
	}
	if s.syncOnWrite {
		if err := s.file.Sync(); err != nil {
			return 0, fmt.Errorf("sync segment %d: %w", s.id, err)
		}
	}

	if s.recordCount%sparseIndexStride == 0 {
		s.index = append(s.index, sparseIndexEntry{lsn: rec.LSN, offset: offset})
	}
	if s.minLSN == 0 || rec.LSN < s.minLSN {
		s.minLSN = rec.LSN
	}
	if rec.LSN > s.maxLSN {
		s.maxLSN = rec.LSN
	}
	s.recordCount++
	s.size += int64(len(frame))
	return offset, nil
}

// Scan iterates over records with LSN >= fromLSN, invoking fn for each decoded frame.
// Returns the last clean byte offset prior to any error so callers can decide whether to truncate.
func (s *Segment) Scan(fromLSN uint64, fn func(Record) error) (int64, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.file == nil {
		return 0, model.WrapError(model.CodeConflict, model.ErrConflict, fmt.Sprintf("segment %d is closed", s.id))
	}

	startOffset := s.lookupOffsetLocked(fromLSN)
	if _, err := s.file.Seek(startOffset, io.SeekStart); err != nil {
		return startOffset, err
	}
	reader := bufio.NewReader(s.file)
	offset := startOffset
	for {
		rec, n, err := DecodeFrame(reader)
		if errors.Is(err, io.EOF) {
			return offset, nil
		}
		if err != nil {
			return offset, err
		}
		offset += n
		if rec.LSN < fromLSN {
			continue
		}
		if err := fn(rec); err != nil {
			return offset, err
		}
	}
}

func (s *Segment) lookupOffsetLocked(fromLSN uint64) int64 {
	if fromLSN == 0 || len(s.index) == 0 {
		return 0
	}
	idx := sort.Search(len(s.index), func(i int) bool {
		return s.index[i].lsn > fromLSN
	})
	if idx == 0 {
		return 0
	}
	return s.index[idx-1].offset
}

// TruncateTo cuts the segment file at offset (used for torn-tail recovery) and rebuilds its index.
func (s *Segment) TruncateTo(offset int64) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.file == nil {
		return model.WrapError(model.CodeConflict, model.ErrConflict, "segment is closed")
	}
	if offset < 0 || offset > s.size {
		return model.WrapError(model.CodeInvalidInput, model.ErrInvalidInput, "invalid truncate offset")
	}
	if err := s.file.Truncate(offset); err != nil {
		return fmt.Errorf("truncate segment %d to %d: %w", s.id, offset, err)
	}
	if err := s.file.Sync(); err != nil {
		return fmt.Errorf("sync truncated segment %d: %w", s.id, err)
	}
	s.size = offset
	return s.buildIndexLocked()
}

// Seal marks the segment read-only and flushes pending writes to disk.
func (s *Segment) Seal() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.sealed = true
	if s.file != nil {
		return s.file.Sync()
	}
	return nil
}

// Sync flushes the underlying OS file buffers.
func (s *Segment) Sync() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.file == nil {
		return nil
	}
	return s.file.Sync()
}

// Close closes the underlying file descriptor.
func (s *Segment) Close() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.file == nil {
		return nil
	}
	err := s.file.Close()
	s.file = nil
	return err
}

// Stats returns a snapshot of the segment's metadata.
func (s *Segment) Stats() SegmentStats {
	s.mu.Lock()
	defer s.mu.Unlock()
	return SegmentStats{
		ID:          s.id,
		Path:        s.path,
		SizeBytes:   s.size,
		RecordCount: s.recordCount,
		MinLSN:      s.minLSN,
		MaxLSN:      s.maxLSN,
		Sealed:      s.sealed,
	}
}

// ID returns the numeric identifier of the segment.
func (s *Segment) ID() int {
	return s.id
}

// Path returns the filesystem path of the segment.
func (s *Segment) Path() string {
	return s.path
}
""",
    'internal/wal/wal_test.go': r"""package wal

import (
	"bytes"
	"errors"
	"os"
	"testing"
	"time"

	"github.com/chronoflow/engine/internal/model"
)

func TestRecordEncodeDecodeAndCorruption(t *testing.T) {
	t.Parallel()
	orig := Record{
		LSN:        42,
		Op:         OpLeaseAcquired,
		Timestamp:  time.Date(2026, 3, 1, 10, 0, 0, 0, time.UTC).UnixNano(),
		JobID:      "job-42",
		TenantID:   "tenant-alpha",
		FenceToken: 9,
		Payload:    []byte(`{"worker":"w1"}`),
	}

	frame, err := EncodeFrame(orig)
	if err != nil {
		t.Fatalf("EncodeFrame failed: %v", err)
	}
	dec, n, err := DecodeFrame(bytes.NewReader(frame))
	if err != nil {
		t.Fatalf("DecodeFrame failed: %v", err)
	}
	if int(n) != len(frame) {
		t.Fatalf("consumed = %d, want %d", n, len(frame))
	}
	if dec.LSN != orig.LSN || dec.Op != orig.Op || dec.FenceToken != orig.FenceToken || dec.JobID != orig.JobID {
		t.Fatalf("decoded mismatch: got %+v want %+v", dec, orig)
	}

	// Corrupt a byte inside payload -> ErrCorruptWAL.
	corrupted := append([]byte(nil), frame...)
	corrupted[len(corrupted)-6] ^= 0x5A
	if _, _, err := DecodeFrame(bytes.NewReader(corrupted)); !errors.Is(err, model.ErrCorruptWAL) {
		t.Fatalf("expected ErrCorruptWAL on bitflip, got %v", err)
	}

	// Truncate frame -> ErrTruncatedRecord.
	truncated := frame[:len(frame)-5]
	if _, _, err := DecodeFrame(bytes.NewReader(truncated)); !errors.Is(err, model.ErrTruncatedRecord) {
		t.Fatalf("expected ErrTruncatedRecord on short frame, got %v", err)
	}
}

func TestWALBasicAppendAndReplayFromLSN(t *testing.T) {
	t.Parallel()
	dir := t.TempDir()
	w, err := Open(Options{Dir: dir, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("Open failed: %v", err)
	}

	for i := 1; i <= 5; i++ {
		lsn, err := w.Append(Record{
			Op:       OpJobSubmitted,
			JobID:    model.JobID("job"),
			TenantID: "t1",
			Payload:  []byte("payload"),
		})
		if err != nil {
			t.Fatalf("Append %d failed: %v", i, err)
		}
		if lsn != uint64(i) {
			t.Fatalf("LSN = %d, want %d", lsn, i)
		}
	}
	if err := w.Close(); err != nil {
		t.Fatalf("Close failed: %v", err)
	}

	reopened, err := Open(Options{Dir: dir, MaxSegmentBytes: 4096})
	if err != nil {
		t.Fatalf("reopen failed: %v", err)
	}
	defer func() { _ = reopened.Close() }()

	var got []uint64
	if err := reopened.Replay(3, func(r Record) error {
		got = append(got, r.LSN)
		return nil
	}); err != nil {
		t.Fatalf("Replay(3) failed: %v", err)
	}
	if len(got) != 3 || got[0] != 3 || got[1] != 4 || got[2] != 5 {
		t.Fatalf("Replay(3) LSNs = %v, want [3 4 5]", got)
	}
}

func TestWALRecoveryOrderingAndCompactionFences(t *testing.T) {
	t.Parallel()

	t.Run("numeric_segment_ordering_beyond_ten", func(t *testing.T) {
		dir := t.TempDir()
		w, err := Open(Options{Dir: dir, MaxSegmentBytes: 128})
		if err != nil {
			t.Fatalf("Open failed: %v", err)
		}

		const total = 15
		for i := 1; i <= total; i++ {
			_, err := w.Append(Record{
				Op:       OpJobSubmitted,
				JobID:    model.JobID("job"),
				TenantID: "t1",
				Payload:  bytes.Repeat([]byte("x"), 110),
			})
			if err != nil {
				t.Fatalf("Append %d failed: %v", i, err)
			}
		}
		if len(w.Segments()) < 12 {
			t.Fatalf("expected >= 12 segments, got %d", len(w.Segments()))
		}
		if err := w.Close(); err != nil {
			t.Fatalf("Close failed: %v", err)
		}

		reopened, err := Open(Options{Dir: dir, MaxSegmentBytes: 128})
		if err != nil {
			t.Fatalf("reopen failed: %v", err)
		}
		defer func() { _ = reopened.Close() }()

		var prev uint64
		count := 0
		if err := reopened.Replay(0, func(r Record) error {
			if r.LSN != prev+1 {
				t.Errorf("non-monotonic replay order: got LSN %d after %d", r.LSN, prev)
			}
			prev = r.LSN
			count++
			return nil
		}); err != nil {
			t.Fatalf("Replay failed: %v", err)
		}
		if count != total {
			t.Fatalf("replayed %d records, want %d", count, total)
		}
	})

	t.Run("truncate_final_torn_tail", func(t *testing.T) {
		dir := t.TempDir()
		w, err := Open(Options{Dir: dir, MaxSegmentBytes: 4096})
		if err != nil {
			t.Fatalf("Open failed: %v", err)
		}
		_, _ = w.Append(Record{Op: OpJobSubmitted, JobID: "j1", TenantID: "t1", Payload: []byte("ok-1")})
		_, _ = w.Append(Record{Op: OpJobSubmitted, JobID: "j2", TenantID: "t1", Payload: []byte("ok-2")})
		segPath := w.SegmentPath(1)
		_ = w.Close()

		// Append a partial/torn frame tail simulating crash mid-write on final segment.
		partial, err := EncodeFrame(Record{LSN: 3, Op: OpJobSubmitted, JobID: "j3", TenantID: "t1", Payload: []byte("partial-write")})
		if err != nil {
			t.Fatalf("EncodeFrame failed: %v", err)
		}
		f, err := os.OpenFile(segPath, os.O_APPEND|os.O_WRONLY, 0o644)
		if err != nil {
			t.Fatalf("OpenFile failed: %v", err)
		}
		_, _ = f.Write(partial[:len(partial)/2])
		_ = f.Close()

		reopened, err := Open(Options{Dir: dir, MaxSegmentBytes: 4096})
		if err != nil {
			t.Fatalf("reopen failed: %v", err)
		}
		defer func() { _ = reopened.Close() }()

		var ids []model.JobID
		if err := reopened.Replay(0, func(r Record) error {
			ids = append(ids, r.JobID)
			return nil
		}); err != nil {
			t.Fatalf("expected Replay to truncate torn final tail cleanly, got error: %v", err)
		}
		if len(ids) != 2 || ids[0] != "j1" || ids[1] != "j2" {
			t.Fatalf("recovered job IDs = %v, want [j1 j2]", ids)
		}

		// Subsequent append after torn-tail truncation must succeed and be replayable.
		lsn, err := reopened.Append(Record{Op: OpJobSubmitted, JobID: "j4", TenantID: "t1", Payload: []byte("after")})
		if err != nil {
			t.Fatalf("Append after tail recovery failed: %v", err)
		}
		if lsn != 3 {
			t.Fatalf("post-recovery LSN = %d, want 3", lsn)
		}
	})

	t.Run("compactor_preserves_max_fence_token", func(t *testing.T) {
		dir := t.TempDir()
		w, err := Open(Options{Dir: dir, MaxSegmentBytes: 4096})
		if err != nil {
			t.Fatalf("Open failed: %v", err)
		}
		defer func() { _ = w.Close() }()

		_, _ = w.Append(Record{Op: OpJobSubmitted, JobID: "j-cancel", TenantID: "t1", Payload: []byte(`{"id":"j-cancel"}`)})
		_, _ = w.Append(Record{Op: OpLeaseAcquired, JobID: "j-cancel", TenantID: "t1", FenceToken: 11})
		_, _ = w.Append(Record{Op: OpJobCancelled, JobID: "j-cancel", TenantID: "t1", FenceToken: 0})
		if _, err := w.Rotate(); err != nil {
			t.Fatalf("Rotate failed: %v", err)
		}

		comp := NewCompactor(func() time.Time { return time.Date(2026, 3, 1, 12, 0, 0, 0, time.UTC) })
		summary, err := comp.Compact(w, 1)
		if err != nil {
			t.Fatalf("Compact failed: %v", err)
		}
		if summary.MaxFenceToken != 11 {
			t.Fatalf("CompactionSummary.MaxFenceToken = %d, want 11", summary.MaxFenceToken)
		}

		var checkpoint Record
		found := false
		if err := w.Replay(0, func(r Record) error {
			if r.Op == OpSnapshotCheckpoint {
				checkpoint = r
				found = true
			}
			return nil
		}); err != nil {
			t.Fatalf("Replay after compaction failed: %v", err)
		}
		if !found {
			t.Fatal("expected OpSnapshotCheckpoint record after compaction")
		}
		if checkpoint.FenceToken != 11 {
			t.Fatalf("checkpoint record FenceToken = %d, want 11", checkpoint.FenceToken)
		}
		snap, err := DecodeCheckpointSnapshot(checkpoint.Payload)
		if err != nil {
			t.Fatalf("DecodeCheckpointSnapshot failed: %v", err)
		}
		if len(snap.Jobs) != 1 || snap.Jobs[0].MaxFenceToken != 11 {
			t.Fatalf("expected compacted job to retain MaxFenceToken=11, got %+v", snap.Jobs)
		}
	})
}
""",
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        dst = workspace / rel_path
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial fixture"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
