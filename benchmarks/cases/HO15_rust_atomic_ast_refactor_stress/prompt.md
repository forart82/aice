# Migrate Multi-Crate Query Pipeline to Structured Error Contexts, `ExecutionContext`, and Generic `ResultSink<T>`

This Rust workspace contains four standard-library crates:
- `crates/pipeline-core` (`pipeline_core`): source spans, AST, DSL parser, and error types.
- `crates/pipeline-planner` (`pipeline_planner`): schema validation, query planner, and optimization passes.
- `crates/pipeline-executor` (`pipeline_executor`): data sources, row evaluation, result sinks, and execution engine.
- `crates/pipeline-reporter` (`pipeline_reporter`): output formatters, diagnostic rendering, and end-to-end runner.

Currently, errors are represented by a flat enum `PipelineError` without source spans or stage metadata, traits do not thread an `ExecutionContext`, and `ResultSink` is hardcoded to `Record` without a flush lifecycle.

Perform the complete v2 API migration across all four crates cleanly and atomically.

## Exact Migration Specification

### 1. Structured Errors & `ExecutionContext` (`pipeline_core`)
Export the following public types from `pipeline_core` (re-exported at the crate root as well as `pipeline_core::error`):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorStage {
    Parse,
    Validate,
    Plan,
    Optimize,
    Execute,
    Report,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Syntax,
    UnknownField,
    TypeMismatch,
    InvalidLimit,
    EmptyPipeline,
    MissingSource,
    SinkFailure,
    FormatFailure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorContext {
    pub stage: ErrorStage,
    pub span: Option<Span>,
    pub field: Option<String>,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineError {
    pub kind: ErrorKind,
    pub message: String,
    pub context: ErrorContext,
}

pub type PipelineResult<T> = Result<T, PipelineError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionContext {
    pub request_id: String,
    pub max_rows: Option<usize>,
    pub strict_types: bool,
}
```

Required methods and formatting:
- `PipelineError::new(kind: ErrorKind, stage: ErrorStage, message: impl Into<String>) -> Self` (initializes `span`, `field`, `hint` to `None`).
- `PipelineError::with_span(mut self, span: Span) -> Self`
- `PipelineError::with_field(mut self, field: impl Into<String>) -> Self`
- `PipelineError::with_hint(mut self, hint: impl Into<String>) -> Self`
- `Display` for `ErrorStage`: uppercase labels `"PARSE"`, `"VALIDATE"`, `"PLAN"`, `"OPTIMIZE"`, `"EXECUTE"`, `"REPORT"`.
- `Display` for `ErrorKind`: uppercase labels `"SYNTAX"`, `"UNKNOWN_FIELD"`, `"TYPE_MISMATCH"`, `"INVALID_LIMIT"`, `"EMPTY_PIPELINE"`, `"MISSING_SOURCE"`, `"SINK_FAILURE"`, `"FORMAT_FAILURE"`.
- `Display` for `PipelineError`: `"[<STAGE>:<KIND>] <message>"`, appending `" at <line>:<column>"` when `context.span` is `Some`, `" (field: <field>)"` when `context.field` is `Some`, and `" | hint: <hint>"` when `context.hint` is `Some`. Must still implement `std::error::Error`.
- `ExecutionContext::new(request_id: impl Into<String>) -> Self` (defaults: `max_rows: None`, `strict_types: false`), `with_max_rows(mut self, max: usize) -> Self`, and `with_strict_types(mut self, strict: bool) -> Self`.

### 2. Source Spans on AST & Parser (`pipeline_core`)
- Add `pub span: Span` to `StageNode` (`pub struct StageNode { pub kind: StageKind, pub span: Span }`).
- `parse_query(input: &str) -> PipelineResult<QueryAst>` must record accurate 1-based `(line, column, len)` `Span` values for each parsed stage (trimmed of leading/trailing whitespace within each `|` segment).
- Error mapping in `parse_query`:
  - Empty/whitespace-only query -> `ErrorKind::EmptyPipeline`, `ErrorStage::Parse`.
  - First stage is not `FROM ...` -> `ErrorKind::MissingSource`, `ErrorStage::Parse`, with stage `span`.
  - `LIMIT 0` or invalid non-positive limit -> `ErrorKind::InvalidLimit`, `ErrorStage::Parse`, with stage `span`.
  - Other syntax/token errors -> `ErrorKind::Syntax`, `ErrorStage::Parse`, with stage `span`.

### 3. Context-Aware Validation, Planning, and Optimization (`pipeline_planner`)
Update trait signatures and implementations:
- `SchemaValidator::validate(&self, ast: &QueryAst, schema: &Schema, ctx: &ExecutionContext) -> PipelineResult<()>` (update both `StrictValidator` and `StructuralValidator`)
  - `StrictValidator` must populate `ErrorStage::Validate`, `context.span = Some(stage.span)`, and `context.field = Some(field.clone())` (plus a helpful `hint`) when reporting `ErrorKind::UnknownField` or `ErrorKind::TypeMismatch`.
  - Empty stage list -> `ErrorKind::EmptyPipeline` (`ErrorStage::Validate`); missing leading `FROM` -> `ErrorKind::MissingSource` (`ErrorStage::Validate`).
- `Planner::plan(&self, ast: &QueryAst, schema: &Schema, ctx: &ExecutionContext) -> PipelineResult<ExecutionPlan>`
- `OptimizationPass::apply(&self, plan: ExecutionPlan, ctx: &ExecutionContext) -> PipelineResult<ExecutionPlan>`
- `Optimizer::optimize(&self, plan: ExecutionPlan, ctx: &ExecutionContext) -> PipelineResult<ExecutionPlan>`

### 4. Generic `ResultSink<T>` and Context-Aware `Executor` (`pipeline_executor`)
- Generalize `ResultSink` with a default type parameter and flush hook:
  ```rust
  pub trait ResultSink<T = Record> {
      fn emit(&mut self, item: T, ctx: &ExecutionContext) -> PipelineResult<()>;
      fn flush(&mut self, ctx: &ExecutionContext) -> PipelineResult<()>;
  }
  ```
- Make `VecSink<T = Record>` generic over `T` (implementing `ResultSink<T>`) with `new()`, `records(&self) -> &[T]`, `into_records(self) -> Vec<T>`, and `is_flushed(&self) -> bool`.
- Update `CountingSink` to implement `ResultSink<Record>` and expose `count(&self) -> usize` and `is_flushed(&self) -> bool`.
- Update `DataSource::scan(&self, source: &str) -> PipelineResult<Vec<Record>>`; missing tables in `MemorySource` return `ErrorKind::MissingSource` at `ErrorStage::Execute`.
- Add `pub truncated_by_context: bool` to `ExecutionSummary`.
- Update `Executor::execute`:
  ```rust
  pub fn execute<S: DataSource, K: ResultSink<Record>>(
      &self,
      plan: &ExecutionPlan,
      source: &S,
      sink: &mut K,
      ctx: &ExecutionContext,
  ) -> PipelineResult<ExecutionSummary>
  ```
  Behavioral rules:
  - Predicate evaluation (`WHERE`):
    - If record field is missing/`Value::Null` or literal is `Value::Null`: `Eq` matches iff both are missing/Null; `Ne` matches iff exactly one is missing/Null; ordering ops (`Lt`, `Le`, `Gt`, `Ge`) evaluate to `Ok(false)`.
    - If both values are non-Null and have different `Value` variants: when `ctx.strict_types == true`, return `Err(PipelineError::new(ErrorKind::TypeMismatch, ErrorStage::Execute, ...).with_field(field))`; when `ctx.strict_types == false`, evaluate to `Ok(false)`.
  - Row capping (`ctx.max_rows`): after applying query steps (including any query `LIMIT`), if `ctx.max_rows` is `Some(max)` and remaining rows exceed `max`, truncate to `max` and set `summary.truncated_by_context = true`; otherwise `false`.
  - Always invoke `sink.flush(ctx)?` after emitting rows (propagating any `emit` or `flush` error cleanly).

### 5. Context-Aware Reporting & Diagnostic Snippets (`pipeline_reporter`)
- Update `ReportFormatter::format(&self, records: &[Record], summary: &ExecutionSummary, ctx: &ExecutionContext) -> PipelineResult<String>` and all implementors (`TableFormatter`, `CsvFormatter`, `JsonLinesFormatter`, `SummaryFormatter`).
- Update `DiagnosticReport` and `render_diagnostic`:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct DiagnosticReport {
      pub header: String,
      pub stage: ErrorStage,
      pub kind: ErrorKind,
      pub location: Option<String>,
      pub snippet: Option<String>,
      pub hint: Option<String>,
  }

  pub fn render_diagnostic(
      err: &PipelineError,
      source_query: Option<&str>,
  ) -> DiagnosticReport
  ```
  - `header`: `err.to_string()`.
  - `location`: `err.context.span.map(|s| format!("{}:{}", s.line, s.column))`.
  - `snippet`: when both `err.context.span` (with `line >= 1`) and `source_query` are `Some`, extract the 1-based target line from `source_query` and format `"<line>\n<spaces><carets>"` where `<spaces>` is `span.column.saturating_sub(1)` spaces and `<carets>` is `span.len.max(1)` `^` characters (or `None` if line is out of range or inputs are `None`).
- Update `RunOutput` to include `pub request_id: String` (populated from `ctx.request_id.clone()`) and update `PipelineRunner::run` to accept `ctx: &ExecutionContext` and return `PipelineResult<RunOutput>`.

## Requirements
1. Keep all existing baseline unit and integration test names intact and migrated to the new v2 API (do not delete or weaken existing tests).
2. Add at least **3 new tests** across the workspace covering structured error contexts/spans, strict vs lenient execution typing, `ctx.max_rows` truncation, `ResultSink<T>` flushing/errors, and diagnostic snippets.
3. Ensure `cargo test --workspace --offline` and `cargo clippy --workspace --all-targets --offline -- -D warnings` both pass with zero warnings.
