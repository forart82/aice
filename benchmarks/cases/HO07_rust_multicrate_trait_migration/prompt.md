# Multi-Crate Telemetry Routing Trait Migration & Quota Policy

This Rust workspace implements a 5-crate telemetry routing and policy engine (`mesh_core`, `mesh_policy`, `mesh_sinks`, `mesh_router`, `mesh_pipeline`). The baseline workspace compiles and passes its existing test suite.

Your task is to migrate the core `EventSink` delivery contract across all five workspace crates to propagate structured delivery context and attempt/trace metadata, and to implement a new window-based tenant byte quota policy rule.

## Requirements

### 1. Core Delivery Contract Migration (`mesh_core`)
1. Add a public struct `DeliveryContext` in `mesh_core::event` and re-export it from `mesh_core`:
   - Public fields:
     - `pub trace_id: String`
     - `pub attempt: u32`
     - `pub is_dlq: bool`
     - `pub origin_route: Option<String>`
   - Derive `Debug, Clone, PartialEq, Eq`.
   - Implement public methods:
     - `pub fn new(trace_id: impl Into<String>) -> Self` (initializes `attempt: 1`, `is_dlq: false`, `origin_route: None`)
     - `pub fn with_attempt(&self, attempt: u32) -> Self`
     - `pub fn with_route(&self, route: impl Into<String>) -> Self`
     - `pub fn for_dlq(&self) -> Self` (returns a clone with `is_dlq: true`)
2. Extend `DispatchReceipt` in `mesh_core::error` with two public fields:
   - `pub trace_id: String`
   - `pub attempts: u32`
3. Extend `DispatchError` in `mesh_core::error` with a new variant:
   - `QuotaExceeded { tenant: String, limit_bytes: usize, attempted_bytes: usize }`
   - Update `Display`, `error_code()` (return `"QUOTA_EXCEEDED"`), and `is_retryable()` (must return `false` for `QuotaExceeded`).
4. Update `EventSink::deliver` in `mesh_core::sink` (and all blanket/concrete implementations in `mesh_core`) to accept `ctx: &DeliveryContext`:
   ```rust
   fn deliver(
       &self,
       event: &EventEnvelope,
       ctx: &DeliveryContext,
   ) -> Result<DispatchReceipt, DispatchError>;
   ```

### 2. Sink & Decorator Propagation (`mesh_sinks`)
1. Update `MemorySink` and `PartitionedSink` to accept `ctx: &DeliveryContext`, populate `trace_id: ctx.trace_id.clone()` and `attempts: ctx.attempt` in returned `DispatchReceipt` values, and record delivered contexts:
   - `MemorySink::recorded_contexts(&self) -> Vec<DeliveryContext>`
   - `PartitionedSink::recorded_contexts_for_tenant(&self, tenant: &str) -> Vec<DeliveryContext>`
2. Update all decorators (`RedactingSink`, `MetricsSink`, `RetrySink`, `FallbackSink`):
   - `RedactingSink` and `FallbackSink` forward `ctx` to their wrapped sink(s).
   - `MetricsSink`: add `pub dlq_delivered: usize` to `SinkStats`, and increment `dlq_delivered` (in addition to `delivered`) whenever `ctx.is_dlq` is `true` and inner `deliver` returns `Ok`.
   - `RetrySink`: for retry offset `0..=self.max_retries`, invoke the inner sink with `ctx.with_attempt(ctx.attempt + offset)`. Only retry when `err.is_retryable()` is `true`; non-retryable errors (including `CapacityExceeded` and `QuotaExceeded`) must fail immediately on the first attempt without retrying.

### 3. Tenant Byte Quota Policy Rule (`mesh_policy`)
1. Add a new variant to `PolicyDecision` in `mesh_policy::rules`:
   - `RejectQuota { tenant: String, limit_bytes: usize, attempted_bytes: usize }`
2. Implement `TenantByteQuotaRule` in `mesh_policy::rules` and re-export it from `mesh_policy`:
   - Backed by `QuotaTracker` (wrapped for thread-safe interior mutability so `TenantByteQuotaRule: PolicyRule`).
   - Public API:
     - `pub fn new(name: impl Into<String>, window_ms: u64, default_max_bytes: usize) -> Self`
     - `pub fn with_tenant_override(self, tenant: impl Into<String>, max_bytes: usize) -> Self`
     - `pub fn bypass_critical_audit(self, enabled: bool) -> Self` (default `false`)
   - Behavior in `PolicyRule::evaluate(&self, event: &EventEnvelope) -> PolicyDecision`:
     - If `bypass_critical_audit` is enabled and `event.severity == Severity::Critical && event.kind == EventKind::Audit`, return `PolicyDecision::Allow` immediately without checking or charging the quota bucket.
     - Otherwise determine `limit_bytes` (tenant-specific override if configured, else `default_max_bytes`).
     - Attempt to consume `event.payload_bytes` for `(event.tenant, event.timestamp_ms)` in the fixed time window of length `window_ms.max(1)`:
       - If the projected total in the current window is `<= limit_bytes`, commit the usage and return `PolicyDecision::Allow`.
       - If the projected total exceeds `limit_bytes`, do **not** consume/add the rejected event's bytes to the bucket, and return `PolicyDecision::RejectQuota { tenant, limit_bytes, attempted_bytes: projected_total }`.

### 4. Router & Pipeline Integration (`mesh_router`, `mesh_pipeline`)
1. In `mesh_router::RouterDispatcher`:
   - Add `pub fn dispatch_with_context(&self, event: &EventEnvelope, ctx: DeliveryContext) -> Result<DispatchReport, DispatchError>`.
   - Keep `pub fn dispatch(&self, event: &EventEnvelope) -> Result<DispatchReport, DispatchError>` delegating to `dispatch_with_context(event, DeliveryContext::new(format!("trace-{}", event.id)))`.
   - Handle `PolicyDecision::RejectQuota { tenant, limit_bytes, attempted_bytes }` by immediately returning `Err(DispatchError::QuotaExceeded { tenant, limit_bytes, attempted_bytes })` without forwarding to the DLQ sink.
   - Attach `origin_route` to the delivery context via `ctx.with_route(...)`:
     - Use the matched route name when resolved via `RoutingTable`, `"default"` when falling back to the default sink, and `"policy_reroute"` when rerouted by `PolicyDecision::Reroute`.
   - When primary delivery fails and a DLQ sink is configured, deliver to the DLQ sink using `delivery_ctx.for_dlq()` (preserving `trace_id`, `attempt`, and `origin_route` with `is_dlq == true`).
2. In `mesh_pipeline`:
   - Add `pub quota_rejected: usize` to `BatchSummary`.
   - Add `pub fn ingest_with_trace(&self, event: &EventEnvelope, trace_id: impl Into<String>) -> Result<DispatchReport, DispatchError>` to `TelemetryPipeline`.
   - Update `TelemetryPipeline::ingest_batch` so `Err(DispatchError::QuotaExceeded { .. })` increments `summary.quota_rejected` (distinct from `policy_dropped` and `failed`).

### 5. Testing & Verification
- Update all existing unit and integration tests across the workspace to compile and pass with the new contract.
- Add new unit and integration tests covering `DeliveryContext` propagation (including retry attempts, `origin_route`, and DLQ `MetricsSink` accounting) and `TenantByteQuotaRule` (per-tenant overrides, window rollover, non-consumption on rejection, `bypass_critical_audit`, and batch `quota_rejected` tracking).
- Ensure `cargo test --workspace` compiles cleanly and passes all tests without modifying files outside `crates/`.
