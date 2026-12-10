#!/usr/bin/env python3
"""Materialize the self-contained 4-crate Rust query pipeline workspace inside argv[1]."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

BASELINE_VISIBLE_TESTS = 12

FILES: dict[str, str] = {}

FILES[".gitignore"] = """\
/target
/Cargo.lock
"""

FILES["Cargo.toml"] = """\
[workspace]
resolver = "2"
members = [
    "crates/pipeline-core",
    "crates/pipeline-planner",
    "crates/pipeline-executor",
    "crates/pipeline-reporter",
]
"""

FILES["README.md"] = """\
# pipeline-engine

Zero-dependency multi-crate Rust query pipeline engine spanning parsing,
schema validation, logical optimization, row execution, and report formatting.

## Verification

```bash
cargo test --workspace --offline
cargo clippy --workspace --all-targets --offline -- -D warnings
```
"""

# ---------------------------------------------------------------------------
# Crate 1: pipeline-core (4 .rs files)
# ---------------------------------------------------------------------------

FILES["crates/pipeline-core/Cargo.toml"] = """\
[package]
name = "pipeline-core"
version = "0.1.0"
edition = "2021"
"""

FILES["crates/pipeline-core/src/lib.rs"] = """\
pub mod ast;
pub mod error;
pub mod parser;

pub use ast::{CompareOp, QueryAst, Record, SortDir, StageKind, StageNode, Value};
pub use error::{PipelineError, Span};
pub use parser::parse_query;
"""

FILES["crates/pipeline-core/src/error.rs"] = """\
use std::error::Error;
use std::fmt;

/// 1-based source location span within a pipeline query string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub column: usize,
    pub len: usize,
}

impl Span {
    pub fn new(line: usize, column: usize, len: usize) -> Self {
        Self { line, column, len }
    }

    pub fn unknown() -> Self {
        Self {
            line: 0,
            column: 0,
            len: 0,
        }
    }

    pub fn is_known(&self) -> bool {
        self.line > 0 && self.column > 0
    }

    pub fn merge(self, other: Self) -> Self {
        if !self.is_known() {
            return other;
        }
        if !other.is_known() {
            return self;
        }
        if self.line == other.line {
            let start = self.column.min(other.column);
            let end = (self.column + self.len).max(other.column + other.len);
            Self {
                line: self.line,
                column: start,
                len: end.saturating_sub(start),
            }
        } else if self.line < other.line {
            self
        } else {
            other
        }
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// Legacy v1 flat pipeline error enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipelineError {
    Parse(String),
    Validation(String),
    Execution(String),
    Format(String),
}

impl fmt::Display for PipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "parse error: {msg}"),
            Self::Validation(msg) => write!(f, "validation error: {msg}"),
            Self::Execution(msg) => write!(f, "execution error: {msg}"),
            Self::Format(msg) => write!(f, "format error: {msg}"),
        }
    }
}

impl Error for PipelineError {}
"""

FILES["crates/pipeline-core/src/ast.rs"] = r"""use std::collections::BTreeMap;
use std::fmt;

/// Typed scalar value stored in a pipeline Record or query literal.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Value {
    Int(i64),
    Str(String),
    Bool(bool),
    Null,
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Int(_) => "int",
            Self::Str(_) => "str",
            Self::Bool(_) => "bool",
            Self::Null => "null",
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn to_dsl_literal(&self) -> String {
        match self {
            Self::Int(n) => n.to_string(),
            Self::Str(s) => format!("\"{s}\""),
            Self::Bool(b) => b.to_string(),
            Self::Null => "null".to_string(),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(n) => write!(f, "{n}"),
            Self::Str(s) => write!(f, "{s}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Null => write!(f, "null"),
        }
    }
}

/// A deterministic key-value row flowing through the query pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Record {
    pub fields: BTreeMap<String, Value>,
}

impl Record {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_field(mut self, key: impl Into<String>, value: Value) -> Self {
        self.fields.insert(key.into(), value);
        self
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.fields.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.fields.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    pub fn keys(&self) -> Vec<&str> {
        self.fields.keys().map(String::as_str).collect()
    }
}

/// Binary comparison operator supported by WHERE clauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CompareOp {
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "==" => Some(Self::Eq),
            "!=" => Some(Self::Ne),
            "<" => Some(Self::Lt),
            "<=" => Some(Self::Le),
            ">" => Some(Self::Gt),
            ">=" => Some(Self::Ge),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }
}

impl fmt::Display for CompareOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Sort direction for SORT stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }
}

/// Semantic payload of a single pipeline stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageKind {
    From {
        source: String,
    },
    Where {
        field: String,
        op: CompareOp,
        literal: Value,
    },
    Select {
        fields: Vec<String>,
    },
    Sort {
        field: String,
        dir: SortDir,
    },
    Limit {
        count: usize,
    },
}

impl fmt::Display for StageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::From { source } => write!(f, "FROM {source}"),
            Self::Where { field, op, literal } => {
                write!(f, "WHERE {field} {op} {}", literal.to_dsl_literal())
            }
            Self::Select { fields } => write!(f, "SELECT {}", fields.join(", ")),
            Self::Sort { field, dir } => write!(f, "SORT {field} {}", dir.as_str()),
            Self::Limit { count } => write!(f, "LIMIT {count}"),
        }
    }
}

/// A parsed stage node in a QueryAst.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageNode {
    pub kind: StageKind,
}

/// Parsed representation of a pipe-delimited query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryAst {
    pub stages: Vec<StageNode>,
}

impl QueryAst {
    pub fn source_name(&self) -> Option<&str> {
        match self.stages.first().map(|s| &s.kind) {
            Some(StageKind::From { source }) => Some(source.as_str()),
            _ => None,
        }
    }

    pub fn to_dsl(&self) -> String {
        self.stages
            .iter()
            .map(|s| s.kind.to_string())
            .collect::<Vec<_>>()
            .join(" | ")
    }
}
"""

FILES["crates/pipeline-core/src/parser.rs"] = """\
use crate::ast::{CompareOp, QueryAst, SortDir, StageKind, StageNode, Value};
use crate::error::{PipelineError, Span};

struct RawSegment<'a> {
    text: &'a str,
    span: Span,
}

fn split_segments(input: &str) -> Vec<RawSegment<'_>> {
    let mut segments = Vec::new();
    let mut line = 1usize;
    let mut col = 1usize;
    let mut seg_start_idx = 0usize;
    let mut in_quotes = false;

    for (idx, ch) in input.char_indices() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                col += 1;
            }
            '|' if !in_quotes => {
                push_trimmed_segment(input, seg_start_idx, idx, &mut segments);
                seg_start_idx = idx + 1;
                col += 1;
            }
            '\\n' => {
                line += 1;
                col = 1;
            }
            _ => {
                col += 1;
            }
        }
    }
    let _ = (line, col);
    push_trimmed_segment(input, seg_start_idx, input.len(), &mut segments);
    segments
}

fn push_trimmed_segment<'a>(
    input: &'a str,
    start_byte: usize,
    end_byte: usize,
    out: &mut Vec<RawSegment<'a>>,
) {
    let raw = &input[start_byte..end_byte];
    let leading = raw.len() - raw.trim_start().len();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let abs_start = start_byte + leading;
    let (line, col) = byte_offset_to_line_col(input, abs_start);
    let first_line_len = trimmed
        .lines()
        .next()
        .map_or(trimmed.chars().count(), |l| l.chars().count());
    out.push(RawSegment {
        text: trimmed,
        span: Span::new(line, col, first_line_len.max(1)),
    });
}

fn byte_offset_to_line_col(input: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    for (idx, ch) in input.char_indices() {
        if idx >= byte_offset {
            break;
        }
        if ch == '\\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn is_valid_ident(token: &str) -> bool {
    let mut chars = token.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

fn parse_literal(raw: &str) -> Result<Value, PipelineError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') {
        if trimmed.len() >= 2 && trimmed.ends_with('"') {
            return Ok(Value::Str(trimmed[1..trimmed.len() - 1].to_string()));
        }
        return Err(PipelineError::Parse(format!(
            "unterminated string literal: {trimmed}"
        )));
    }
    if trimmed == "true" {
        return Ok(Value::Bool(true));
    }
    if trimmed == "false" {
        return Ok(Value::Bool(false));
    }
    if trimmed == "null" {
        return Ok(Value::Null);
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        return Ok(Value::Int(n));
    }
    Err(PipelineError::Parse(format!("invalid literal: {trimmed}")))
}

fn parse_where_clause(rest: &str) -> Result<StageKind, PipelineError> {
    let mut parts = rest.splitn(3, char::is_whitespace).filter(|s| !s.is_empty());
    let field = parts
        .next()
        .ok_or_else(|| PipelineError::Parse("WHERE requires field name".to_string()))?;
    if !is_valid_ident(field) {
        return Err(PipelineError::Parse(format!(
            "invalid field name in WHERE: {field}"
        )));
    }
    let op_tok = parts
        .next()
        .ok_or_else(|| PipelineError::Parse("WHERE requires comparison operator".to_string()))?;
    let op = CompareOp::parse(op_tok)
        .ok_or_else(|| PipelineError::Parse(format!("unsupported operator: {op_tok}")))?;
    let lit_raw = parts
        .next()
        .ok_or_else(|| PipelineError::Parse("WHERE requires literal value".to_string()))?;
    let literal = parse_literal(lit_raw)?;
    Ok(StageKind::Where {
        field: field.to_string(),
        op,
        literal,
    })
}

fn parse_select_clause(rest: &str) -> Result<StageKind, PipelineError> {
    let mut fields = Vec::new();
    for item in rest.split(',') {
        let name = item.trim();
        if name.is_empty() || !is_valid_ident(name) {
            return Err(PipelineError::Parse(format!(
                "invalid field in SELECT: {name:?}"
            )));
        }
        fields.push(name.to_string());
    }
    if fields.is_empty() {
        return Err(PipelineError::Parse(
            "SELECT requires at least one field".to_string(),
        ));
    }
    Ok(StageKind::Select { fields })
}

fn parse_sort_clause(rest: &str) -> Result<StageKind, PipelineError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens.len() > 2 {
        return Err(PipelineError::Parse(format!(
            "invalid SORT clause: {rest}"
        )));
    }
    let field = tokens[0];
    if !is_valid_ident(field) {
        return Err(PipelineError::Parse(format!(
            "invalid SORT field: {field}"
        )));
    }
    let dir = match tokens.get(1).copied().map(str::to_ascii_uppercase).as_deref() {
        None | Some("ASC") => SortDir::Asc,
        Some("DESC") => SortDir::Desc,
        Some(other) => {
            return Err(PipelineError::Parse(format!(
                "invalid SORT direction: {other}"
            )));
        }
    };
    Ok(StageKind::Sort {
        field: field.to_string(),
        dir,
    })
}

fn parse_limit_clause(rest: &str) -> Result<StageKind, PipelineError> {
    let trimmed = rest.trim();
    let count = trimmed
        .parse::<isize>()
        .map_err(|_| PipelineError::Parse(format!("invalid LIMIT value: {trimmed}")))?;
    if count <= 0 {
        return Err(PipelineError::Parse(format!(
            "LIMIT must be positive, got {count}"
        )));
    }
    Ok(StageKind::Limit {
        count: count as usize,
    })
}

/// Parses a pipe-delimited query DSL string into a QueryAst.
pub fn parse_query(input: &str) -> Result<QueryAst, PipelineError> {
    if input.trim().is_empty() {
        return Err(PipelineError::Parse("empty pipeline query".to_string()));
    }
    let raw_segments = split_segments(input);
    if raw_segments.is_empty() {
        return Err(PipelineError::Parse("empty pipeline query".to_string()));
    }

    let mut stages = Vec::with_capacity(raw_segments.len());
    for (idx, seg) in raw_segments.into_iter().enumerate() {
        let _span = seg.span;
        let mut split = seg.text.splitn(2, char::is_whitespace);
        let keyword = split.next().unwrap_or("").to_ascii_uppercase();
        let rest = split.next().unwrap_or("").trim();

        let kind = match keyword.as_str() {
            "FROM" => {
                if rest.is_empty() || !is_valid_ident(rest) {
                    return Err(PipelineError::Parse(format!(
                        "invalid FROM source: {rest:?}"
                    )));
                }
                StageKind::From {
                    source: rest.to_string(),
                }
            }
            "WHERE" => parse_where_clause(rest)?,
            "SELECT" => parse_select_clause(rest)?,
            "SORT" => parse_sort_clause(rest)?,
            "LIMIT" => parse_limit_clause(rest)?,
            other => {
                return Err(PipelineError::Parse(format!(
                    "unknown pipeline stage: {other}"
                )));
            }
        };

        if idx == 0 && !matches!(kind, StageKind::From { .. }) {
            return Err(PipelineError::Parse(
                "pipeline must start with FROM <source>".to_string(),
            ));
        }
        stages.push(StageNode { kind });
    }

    Ok(QueryAst { stages })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_full_pipeline() {
        let query = r#"FROM requests | WHERE status == "ok" | WHERE latency_ms <= 200 | SELECT service, latency_ms | SORT latency_ms DESC | LIMIT 5"#;
        let ast = parse_query(query).expect("query should parse");
        assert_eq!(ast.stages.len(), 6);
        assert_eq!(ast.source_name(), Some("requests"));
    }

    #[test]
    fn parse_rejects_empty_and_missing_from() {
        assert!(parse_query("   ").is_err());
        assert!(parse_query("SELECT id | LIMIT 2").is_err());
    }

    #[test]
    fn parse_rejects_zero_limit_and_unknown_stage() {
        assert!(parse_query("FROM events | LIMIT 0").is_err());
        assert!(parse_query("FROM events | GROUPBY service").is_err());
    }
}
"""

# ---------------------------------------------------------------------------
# Crate 2: pipeline-planner (4 .rs files)
# ---------------------------------------------------------------------------

FILES["crates/pipeline-planner/Cargo.toml"] = """\
[package]
name = "pipeline-planner"
version = "0.1.0"
edition = "2021"

[dependencies]
pipeline-core = { path = "../pipeline-core" }
"""

FILES["crates/pipeline-planner/src/lib.rs"] = """\
pub mod optimizer;
pub mod plan;
pub mod validator;

pub use optimizer::{
    LimitFusionPass, OptimizationPass, Optimizer, PredicatePushdownPass, RedundantSelectPass,
};
pub use plan::{DefaultPlanner, ExecutionPlan, PlanStep, Planner};
pub use validator::{FieldType, Schema, SchemaValidator, StrictValidator, StructuralValidator};
"""

FILES["crates/pipeline-planner/src/validator.rs"] = r"""use std::collections::BTreeMap;

use pipeline_core::{CompareOp, PipelineError, QueryAst, StageKind, Value};

/// Declared field type inside a table Schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Int,
    Str,
    Bool,
}

impl FieldType {
    pub fn matches_value(self, value: &Value, op: CompareOp) -> bool {
        match value {
            Value::Null => matches!(op, CompareOp::Eq | CompareOp::Ne),
            Value::Int(_) => matches!(self, Self::Int),
            Value::Str(_) => matches!(self, Self::Str),
            Value::Bool(_) => matches!(self, Self::Bool),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Str => "str",
            Self::Bool => "bool",
        }
    }
}

/// Column schema for validating pipeline queries against a data source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schema {
    fields: BTreeMap<String, FieldType>,
}

impl Schema {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_pairs<I, K>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, FieldType)>,
        K: Into<String>,
    {
        let mut schema = Self::new();
        for (k, t) in pairs {
            schema.fields.insert(k.into(), t);
        }
        schema
    }

    pub fn with_field(mut self, name: impl Into<String>, field_type: FieldType) -> Self {
        self.fields.insert(name.into(), field_type);
        self
    }

    pub fn field_type(&self, name: &str) -> Option<FieldType> {
        self.fields.get(name).copied()
    }

    pub fn has_field(&self, name: &str) -> bool {
        self.fields.contains_key(name)
    }

    pub fn field_names(&self) -> Vec<&str> {
        self.fields.keys().map(String::as_str).collect()
    }

    pub fn len(&self) -> usize {
        self.fields.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

/// Validates a parsed QueryAst against a table Schema.
pub trait SchemaValidator {
    fn validate(&self, ast: &QueryAst, schema: &Schema) -> Result<(), PipelineError>;
}

/// Strict schema validator verifying all field references and literal types.
#[derive(Debug, Default, Clone, Copy)]
pub struct StrictValidator;

impl SchemaValidator for StrictValidator {
    fn validate(&self, ast: &QueryAst, schema: &Schema) -> Result<(), PipelineError> {
        if ast.stages.is_empty() {
            return Err(PipelineError::Validation(
                "pipeline contains no stages".to_string(),
            ));
        }
        if !matches!(ast.stages[0].kind, StageKind::From { .. }) {
            return Err(PipelineError::Validation(
                "pipeline must start with FROM".to_string(),
            ));
        }

        for stage in &ast.stages {
            match &stage.kind {
                StageKind::From { .. } => {}
                StageKind::Where { field, op, literal } => {
                    let expected = schema.field_type(field).ok_or_else(|| {
                        PipelineError::Validation(format!("unknown field in WHERE: {field}"))
                    })?;
                    if !expected.matches_value(literal, *op) {
                        return Err(PipelineError::Validation(format!(
                            "type mismatch on field '{field}': expected {}, got {}",
                            expected.as_str(),
                            literal.type_name()
                        )));
                    }
                }
                StageKind::Select { fields } => {
                    for field in fields {
                        if !schema.has_field(field) {
                            return Err(PipelineError::Validation(format!(
                                "unknown field in SELECT: {field}"
                            )));
                        }
                    }
                }
                StageKind::Sort { field, .. } => {
                    if !schema.has_field(field) {
                        return Err(PipelineError::Validation(format!(
                            "unknown field in SORT: {field}"
                        )));
                    }
                }
                StageKind::Limit { count } => {
                    if *count == 0 {
                        return Err(PipelineError::Validation(
                            "LIMIT count must be greater than zero".to_string(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Structural validator that checks stage structure without enforcing column presence.
#[derive(Debug, Default, Clone, Copy)]
pub struct StructuralValidator;

impl SchemaValidator for StructuralValidator {
    fn validate(&self, ast: &QueryAst, _schema: &Schema) -> Result<(), PipelineError> {
        if ast.stages.is_empty() {
            return Err(PipelineError::Validation(
                "pipeline contains no stages".to_string(),
            ));
        }
        if !matches!(ast.stages[0].kind, StageKind::From { .. }) {
            return Err(PipelineError::Validation(
                "pipeline must start with FROM".to_string(),
            ));
        }
        for stage in &ast.stages {
            if let StageKind::Limit { count: 0 } = stage.kind {
                return Err(PipelineError::Validation(
                    "LIMIT count must be greater than zero".to_string(),
                ));
            }
        }
        Ok(())
    }
}
"""

FILES["crates/pipeline-planner/src/plan.rs"] = r"""use std::fmt::Write as _;

use pipeline_core::{CompareOp, PipelineError, QueryAst, SortDir, StageKind, Value};

use crate::validator::{Schema, SchemaValidator, StrictValidator};

/// Executable logical operator inside an ExecutionPlan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanStep {
    Filter {
        field: String,
        op: CompareOp,
        literal: Value,
    },
    Project {
        fields: Vec<String>,
    },
    Sort {
        field: String,
        dir: SortDir,
    },
    Limit {
        count: usize,
    },
}

impl PlanStep {
    pub fn cost_weight(&self) -> usize {
        match self {
            Self::Filter { .. } => 2,
            Self::Project { .. } => 1,
            Self::Sort { .. } => 10,
            Self::Limit { .. } => 1,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Filter { field, op, literal } => {
                format!("Filter({field} {op} {})", literal.to_dsl_literal())
            }
            Self::Project { fields } => format!("Project({})", fields.join(", ")),
            Self::Sort { field, dir } => format!("Sort({field} {})", dir.as_str()),
            Self::Limit { count } => format!("Limit({count})"),
        }
    }
}

/// Validated logical query plan targeting a named source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionPlan {
    pub source: String,
    pub steps: Vec<PlanStep>,
}

impl ExecutionPlan {
    pub fn step_count(&self) -> usize {
        self.steps.len()
    }

    pub fn estimated_cost(&self) -> usize {
        let mut total = 1usize;
        for step in &self.steps {
            total += step.cost_weight();
        }
        total
    }

    pub fn explain(&self) -> String {
        let mut out = format!("Scan({})\n", self.source);
        for (idx, step) in self.steps.iter().enumerate() {
            let _ = writeln!(out, "  {}. {}", idx + 1, step.describe());
        }
        out
    }
}

/// Converts a parsed QueryAst into a validated ExecutionPlan.
pub trait Planner {
    fn plan(&self, ast: &QueryAst, schema: &Schema) -> Result<ExecutionPlan, PipelineError>;
}

/// Default planner backed by a configurable SchemaValidator.
#[derive(Debug, Clone)]
pub struct DefaultPlanner<V = StrictValidator> {
    validator: V,
}

impl Default for DefaultPlanner<StrictValidator> {
    fn default() -> Self {
        Self::new(StrictValidator)
    }
}

impl<V> DefaultPlanner<V> {
    pub fn new(validator: V) -> Self {
        Self { validator }
    }
}

impl<V: SchemaValidator> Planner for DefaultPlanner<V> {
    fn plan(&self, ast: &QueryAst, schema: &Schema) -> Result<ExecutionPlan, PipelineError> {
        self.validator.validate(ast, schema)?;
        let source = ast
            .source_name()
            .ok_or_else(|| PipelineError::Validation("missing FROM source".to_string()))?
            .to_string();

        let mut steps = Vec::new();
        for stage in &ast.stages[1..] {
            match &stage.kind {
                StageKind::From { .. } => {
                    return Err(PipelineError::Validation(
                        "duplicate FROM stage is not allowed".to_string(),
                    ));
                }
                StageKind::Where { field, op, literal } => {
                    steps.push(PlanStep::Filter {
                        field: field.clone(),
                        op: *op,
                        literal: literal.clone(),
                    });
                }
                StageKind::Select { fields } => {
                    steps.push(PlanStep::Project {
                        fields: fields.clone(),
                    });
                }
                StageKind::Sort { field, dir } => {
                    steps.push(PlanStep::Sort {
                        field: field.clone(),
                        dir: *dir,
                    });
                }
                StageKind::Limit { count } => {
                    steps.push(PlanStep::Limit { count: *count });
                }
            }
        }

        Ok(ExecutionPlan { source, steps })
    }
}
"""

FILES["crates/pipeline-planner/src/optimizer.rs"] = """\
use pipeline_core::PipelineError;

use crate::plan::{ExecutionPlan, PlanStep};

/// Logical plan rewrite pass.
pub trait OptimizationPass {
    fn name(&self) -> &'static str;
    fn apply(&self, plan: ExecutionPlan) -> Result<ExecutionPlan, PipelineError>;
}

/// Fuses consecutive Limit steps into the tighter upper bound.
#[derive(Debug, Default, Clone, Copy)]
pub struct LimitFusionPass;

impl OptimizationPass for LimitFusionPass {
    fn name(&self) -> &'static str {
        "limit_fusion"
    }

    fn apply(&self, mut plan: ExecutionPlan) -> Result<ExecutionPlan, PipelineError> {
        let mut fused: Vec<PlanStep> = Vec::with_capacity(plan.steps.len());
        for step in plan.steps.drain(..) {
            match (fused.last_mut(), &step) {
                (Some(PlanStep::Limit { count: prev }), PlanStep::Limit { count: cur }) => {
                    *prev = (*prev).min(*cur);
                }
                _ => fused.push(step),
            }
        }
        plan.steps = fused;
        Ok(plan)
    }
}

/// Pushes Filter steps ahead of Sort steps to minimize sorted cardinality.
#[derive(Debug, Default, Clone, Copy)]
pub struct PredicatePushdownPass;

impl OptimizationPass for PredicatePushdownPass {
    fn name(&self) -> &'static str {
        "predicate_pushdown"
    }

    fn apply(&self, mut plan: ExecutionPlan) -> Result<ExecutionPlan, PipelineError> {
        let mut changed = true;
        while changed {
            changed = false;
            let mut idx = 1;
            while idx < plan.steps.len() {
                let is_sort_then_filter = matches!(
                    (&plan.steps[idx - 1], &plan.steps[idx]),
                    (PlanStep::Sort { .. }, PlanStep::Filter { .. })
                );
                if is_sort_then_filter {
                    plan.steps.swap(idx - 1, idx);
                    changed = true;
                }
                idx += 1;
            }
        }
        Ok(plan)
    }
}

/// Collapses immediately consecutive Project steps into the later projection.
#[derive(Debug, Default, Clone, Copy)]
pub struct RedundantSelectPass;

impl OptimizationPass for RedundantSelectPass {
    fn name(&self) -> &'static str {
        "redundant_select"
    }

    fn apply(&self, mut plan: ExecutionPlan) -> Result<ExecutionPlan, PipelineError> {
        let mut out: Vec<PlanStep> = Vec::with_capacity(plan.steps.len());
        for step in plan.steps.drain(..) {
            if matches!((out.last(), &step), (Some(PlanStep::Project { .. }), PlanStep::Project { .. })) {
                out.pop();
            }
            out.push(step);
        }
        plan.steps = out;
        Ok(plan)
    }
}

/// Runs a sequence of optimization passes in order.
pub struct Optimizer {
    passes: Vec<Box<dyn OptimizationPass>>,
}

impl Optimizer {
    pub fn new(passes: Vec<Box<dyn OptimizationPass>>) -> Self {
        Self { passes }
    }

    pub fn default_pipeline() -> Self {
        Self::new(vec![
            Box::new(PredicatePushdownPass),
            Box::new(LimitFusionPass),
            Box::new(RedundantSelectPass),
        ])
    }

    pub fn pass_names(&self) -> Vec<&'static str> {
        self.passes.iter().map(|p| p.name()).collect()
    }

    pub fn optimize(&self, mut plan: ExecutionPlan) -> Result<ExecutionPlan, PipelineError> {
        for pass in &self.passes {
            plan = pass.apply(plan)?;
        }
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use pipeline_core::parse_query;

    use super::*;
    use crate::plan::{DefaultPlanner, Planner};
    use crate::validator::{FieldType, Schema};

    fn sample_schema() -> Schema {
        Schema::new()
            .with_field("service", FieldType::Str)
            .with_field("latency_ms", FieldType::Int)
            .with_field("ok", FieldType::Bool)
    }

    #[test]
    fn validator_rejects_unknown_field_and_type_mismatch() {
        let planner = DefaultPlanner::default();
        let schema = sample_schema();

        let bad_field = parse_query("FROM metrics | WHERE missing == 1").expect("parse");
        assert!(planner.plan(&bad_field, &schema).is_err());

        let bad_type = parse_query(r#"FROM metrics | WHERE latency_ms == "fast""#).expect("parse");
        assert!(planner.plan(&bad_type, &schema).is_err());
    }

    #[test]
    fn optimizer_pushes_filter_before_sort() {
        let ast = parse_query("FROM metrics | SORT latency_ms DESC | WHERE ok == true").expect("parse");
        let plan = DefaultPlanner::default()
            .plan(&ast, &sample_schema())
            .expect("plan");
        let opt = Optimizer::default_pipeline().optimize(plan).expect("opt");
        assert!(matches!(opt.steps[0], PlanStep::Filter { .. }));
        assert!(matches!(opt.steps[1], PlanStep::Sort { .. }));
    }

    #[test]
    fn optimizer_fuses_consecutive_limits() {
        let ast = parse_query("FROM metrics | LIMIT 20 | LIMIT 5").expect("parse");
        let plan = DefaultPlanner::default()
            .plan(&ast, &sample_schema())
            .expect("plan");
        let opt = Optimizer::default_pipeline().optimize(plan).expect("opt");
        assert_eq!(opt.steps, vec![PlanStep::Limit { count: 5 }]);
    }
}
"""

# ---------------------------------------------------------------------------
# Crate 3: pipeline-executor (3 .rs files)
# ---------------------------------------------------------------------------

FILES["crates/pipeline-executor/Cargo.toml"] = """\
[package]
name = "pipeline-executor"
version = "0.1.0"
edition = "2021"

[dependencies]
pipeline-core = { path = "../pipeline-core" }
pipeline-planner = { path = "../pipeline-planner" }
"""

FILES["crates/pipeline-executor/src/lib.rs"] = """\
pub mod engine;
pub mod sink;

pub use engine::{DataSource, ExecutionSummary, Executor, MemorySource};
pub use sink::{CountingSink, ResultSink, VecSink};
"""

FILES["crates/pipeline-executor/src/sink.rs"] = r"""use pipeline_core::{PipelineError, Record};

/// Consumer of evaluated pipeline records.
pub trait ResultSink {
    fn emit(&mut self, record: Record) -> Result<(), PipelineError>;
}

/// In-memory sink buffering emitted records in a Vec.
#[derive(Debug, Default, Clone)]
pub struct VecSink {
    items: Vec<Record>,
}

impl VecSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            items: Vec::with_capacity(cap),
        }
    }

    pub fn records(&self) -> &[Record] {
        &self.items
    }

    pub fn into_records(self) -> Vec<Record> {
        self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

impl ResultSink for VecSink {
    fn emit(&mut self, record: Record) -> Result<(), PipelineError> {
        self.items.push(record);
        Ok(())
    }
}

/// Lightweight sink counting emitted records without retaining them.
#[derive(Debug, Default, Clone)]
pub struct CountingSink {
    count: usize,
}

impl CountingSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn reset(&mut self) {
        self.count = 0;
    }
}

impl ResultSink for CountingSink {
    fn emit(&mut self, _record: Record) -> Result<(), PipelineError> {
        self.count += 1;
        Ok(())
    }
}
"""

FILES["crates/pipeline-executor/src/engine.rs"] = """\
use std::cmp::Ordering;
use std::collections::BTreeMap;

use pipeline_core::{CompareOp, PipelineError, Record, SortDir, Value};
use pipeline_planner::{ExecutionPlan, PlanStep};

use crate::sink::ResultSink;

/// Read-only source of tabular records.
pub trait DataSource {
    fn scan(&self, source: &str) -> Result<Vec<Record>, PipelineError>;
}

/// In-memory table collection implementing DataSource.
#[derive(Debug, Default, Clone)]
pub struct MemorySource {
    tables: BTreeMap<String, Vec<Record>>,
}

impl MemorySource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_table(mut self, name: impl Into<String>, rows: Vec<Record>) -> Self {
        self.tables.insert(name.into(), rows);
        self
    }

    pub fn table_names(&self) -> Vec<&str> {
        self.tables.keys().map(String::as_str).collect()
    }
}

impl DataSource for MemorySource {
    fn scan(&self, source: &str) -> Result<Vec<Record>, PipelineError> {
        self.tables
            .get(source)
            .cloned()
            .ok_or_else(|| PipelineError::Execution(format!("unknown data source: {source}")))
    }
}

/// Summary counters returned after executing a query plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionSummary {
    pub source: String,
    pub rows_scanned: usize,
    pub rows_emitted: usize,
}

/// Executes validated ExecutionPlans over a DataSource into a ResultSink.
#[derive(Debug, Default, Clone, Copy)]
pub struct Executor;

impl Executor {
    pub fn new() -> Self {
        Self
    }

    pub fn execute<S: DataSource, K: ResultSink>(
        &self,
        plan: &ExecutionPlan,
        source: &S,
        sink: &mut K,
    ) -> Result<ExecutionSummary, PipelineError> {
        let mut rows = source.scan(&plan.source)?;
        let rows_scanned = rows.len();

        for step in &plan.steps {
            match step {
                PlanStep::Filter { field, op, literal } => {
                    rows.retain(|rec| eval_predicate(rec, field, *op, literal));
                }
                PlanStep::Project { fields } => {
                    rows = rows
                        .into_iter()
                        .map(|rec| project_record(&rec, fields))
                        .collect();
                }
                PlanStep::Sort { field, dir } => {
                    rows.sort_by(|a, b| compare_records(a, b, field, *dir));
                }
                PlanStep::Limit { count } => {
                    rows.truncate(*count);
                }
            }
        }

        let rows_emitted = rows.len();
        for rec in rows {
            sink.emit(rec)?;
        }

        Ok(ExecutionSummary {
            source: plan.source.clone(),
            rows_scanned,
            rows_emitted,
        })
    }
}

pub fn eval_predicate(record: &Record, field: &str, op: CompareOp, literal: &Value) -> bool {
    let actual = record.get(field).unwrap_or(&Value::Null);
    if actual.is_null() || literal.is_null() {
        return match op {
            CompareOp::Eq => actual.is_null() && literal.is_null(),
            CompareOp::Ne => actual.is_null() != literal.is_null(),
            CompareOp::Lt | CompareOp::Le | CompareOp::Gt | CompareOp::Ge => false,
        };
    }

    let ord = match (actual, literal) {
        (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
        (Value::Str(a), Value::Str(b)) => Some(a.cmp(b)),
        (Value::Bool(a), Value::Bool(b)) => Some(a.cmp(b)),
        _ => None,
    };

    match (op, ord) {
        (CompareOp::Eq, Some(o)) => o == Ordering::Equal,
        (CompareOp::Ne, Some(o)) => o != Ordering::Equal,
        (CompareOp::Lt, Some(o)) => o == Ordering::Less,
        (CompareOp::Le, Some(o)) => o != Ordering::Greater,
        (CompareOp::Gt, Some(o)) => o == Ordering::Greater,
        (CompareOp::Ge, Some(o)) => o != Ordering::Less,
        (_, None) => false,
    }
}

pub fn project_record(record: &Record, fields: &[String]) -> Record {
    let mut out = Record::new();
    for f in fields {
        let val = record.get(f).cloned().unwrap_or(Value::Null);
        out.fields.insert(f.clone(), val);
    }
    out
}

pub fn compare_records(a: &Record, b: &Record, field: &str, dir: SortDir) -> Ordering {
    let va = a.get(field).unwrap_or(&Value::Null);
    let vb = b.get(field).unwrap_or(&Value::Null);
    let base = va.cmp(vb);
    match dir {
        SortDir::Asc => base,
        SortDir::Desc => base.reverse(),
    }
}

#[cfg(test)]
mod tests {
    use pipeline_core::parse_query;
    use pipeline_planner::{DefaultPlanner, FieldType, Planner, Schema};

    use super::*;
    use crate::sink::{CountingSink, VecSink};

    fn fixture_source() -> MemorySource {
        MemorySource::new().with_table(
            "jobs",
            vec![
                Record::new()
                    .with_field("id", Value::Int(1))
                    .with_field("region", Value::Str("eu".to_string()))
                    .with_field("cost", Value::Int(30)),
                Record::new()
                    .with_field("id", Value::Int(2))
                    .with_field("region", Value::Str("us".to_string()))
                    .with_field("cost", Value::Int(10)),
                Record::new()
                    .with_field("id", Value::Int(3))
                    .with_field("region", Value::Str("eu".to_string()))
                    .with_field("cost", Value::Int(50)),
            ],
        )
    }

    fn fixture_schema() -> Schema {
        Schema::new()
            .with_field("id", FieldType::Int)
            .with_field("region", FieldType::Str)
            .with_field("cost", FieldType::Int)
    }

    #[test]
    fn executor_filters_sorts_and_projects() {
        let ast = parse_query(r#"FROM jobs | WHERE region == "eu" | SORT cost DESC | SELECT id, cost"#)
            .expect("parse");
        let plan = DefaultPlanner::default()
            .plan(&ast, &fixture_schema())
            .expect("plan");
        let mut sink = VecSink::new();
        let summary = Executor::new()
            .execute(&plan, &fixture_source(), &mut sink)
            .expect("exec");
        assert_eq!(summary.rows_scanned, 3);
        assert_eq!(summary.rows_emitted, 2);
        assert_eq!(sink.records()[0].get("id"), Some(&Value::Int(3)));
        assert_eq!(sink.records()[1].get("id"), Some(&Value::Int(1)));
        assert_eq!(sink.records()[0].get("region"), None);
    }

    #[test]
    fn executor_counting_sink_and_limit() {
        let ast = parse_query("FROM jobs | LIMIT 2").expect("parse");
        let plan = DefaultPlanner::default()
            .plan(&ast, &fixture_schema())
            .expect("plan");
        let mut sink = CountingSink::new();
        let summary = Executor::new()
            .execute(&plan, &fixture_source(), &mut sink)
            .expect("exec");
        assert_eq!(summary.rows_emitted, 2);
        assert_eq!(sink.count(), 2);
    }

    #[test]
    fn executor_reports_missing_source() {
        let ast = parse_query("FROM nonexistent | LIMIT 1").expect("parse");
        let plan = DefaultPlanner::default()
            .plan(&ast, &fixture_schema())
            .expect("plan");
        let mut sink = VecSink::new();
        assert!(Executor::new()
            .execute(&plan, &fixture_source(), &mut sink)
            .is_err());
    }
}
"""

# ---------------------------------------------------------------------------
# Crate 4: pipeline-reporter (5 .rs files including tests/integration_test.rs)
# ---------------------------------------------------------------------------

FILES["crates/pipeline-reporter/Cargo.toml"] = """\
[package]
name = "pipeline-reporter"
version = "0.1.0"
edition = "2021"

[dependencies]
pipeline-core = { path = "../pipeline-core" }
pipeline-planner = { path = "../pipeline-planner" }
pipeline-executor = { path = "../pipeline-executor" }
"""

FILES["crates/pipeline-reporter/src/lib.rs"] = r"""pub mod diagnostic;
pub mod format;
pub mod runner;

pub use diagnostic::{render_diagnostic, DiagnosticReport};
pub use format::{CsvFormatter, JsonLinesFormatter, ReportFormatter, SummaryFormatter, TableFormatter};
pub use runner::{PipelineRunner, RunOutput};
"""

FILES["crates/pipeline-reporter/src/format.rs"] = r"""use std::collections::BTreeSet;
use std::fmt::Write as _;

use pipeline_core::{PipelineError, Record, Value};
use pipeline_executor::ExecutionSummary;

/// Formats evaluated records and summary metadata into a serialized report.
pub trait ReportFormatter {
    fn format(
        &self,
        records: &[Record],
        summary: &ExecutionSummary,
    ) -> Result<String, PipelineError>;
}

fn collect_columns(records: &[Record]) -> Vec<String> {
    let mut cols = BTreeSet::new();
    for rec in records {
        for key in rec.fields.keys() {
            cols.insert(key.clone());
        }
    }
    cols.into_iter().collect()
}

/// Human-readable ASCII table formatter.
#[derive(Debug, Default, Clone, Copy)]
pub struct TableFormatter;

impl ReportFormatter for TableFormatter {
    fn format(
        &self,
        records: &[Record],
        summary: &ExecutionSummary,
    ) -> Result<String, PipelineError> {
        let cols = collect_columns(records);
        let mut out = String::new();
        if !cols.is_empty() {
            out.push_str(&cols.join(" | "));
            out.push('\n');
            for rec in records {
                let row: Vec<String> = cols
                    .iter()
                    .map(|c| {
                        rec.get(c)
                            .map_or_else(|| "null".to_string(), ToString::to_string)
                    })
                    .collect();
                out.push_str(&row.join(" | "));
                out.push('\n');
            }
        }
        let _ = writeln!(
            out,
            "-- source={} scanned={} emitted={}",
            summary.source, summary.rows_scanned, summary.rows_emitted
        );
        Ok(out)
    }
}

/// Comma-separated values formatter with RFC-style quote escaping.
#[derive(Debug, Default, Clone, Copy)]
pub struct CsvFormatter;

fn escape_csv(val: &str) -> String {
    if val.contains(',') || val.contains('"') || val.contains('\n') {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val.to_string()
    }
}

impl ReportFormatter for CsvFormatter {
    fn format(
        &self,
        records: &[Record],
        _summary: &ExecutionSummary,
    ) -> Result<String, PipelineError> {
        let cols = collect_columns(records);
        if cols.is_empty() {
            return Ok(String::new());
        }
        let mut out = String::new();
        out.push_str(&cols.join(","));
        out.push('\n');
        for rec in records {
            let row: Vec<String> = cols
                .iter()
                .map(|c| {
                    let s = rec
                        .get(c)
                        .map_or_else(|| "null".to_string(), ToString::to_string);
                    escape_csv(&s)
                })
                .collect();
            out.push_str(&row.join(","));
            out.push('\n');
        }
        Ok(out)
    }
}

/// Newline-delimited JSON formatter (stdlib-only, deterministic key order).
#[derive(Debug, Default, Clone, Copy)]
pub struct JsonLinesFormatter;

fn format_json_value(v: &Value) -> String {
    match v {
        Value::Int(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        Value::Str(s) => {
            let escaped = s
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n");
            format!("\"{escaped}\"")
        }
    }
}

impl ReportFormatter for JsonLinesFormatter {
    fn format(
        &self,
        records: &[Record],
        _summary: &ExecutionSummary,
    ) -> Result<String, PipelineError> {
        let mut out = String::new();
        for rec in records {
            out.push('{');
            for (idx, (k, v)) in rec.fields.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                let _ = write!(out, "\"{}\":{}", k, format_json_value(v));
            }
            out.push_str("}\n");
        }
        Ok(out)
    }
}

/// Compact metadata-only summary formatter.
#[derive(Debug, Default, Clone, Copy)]
pub struct SummaryFormatter;

impl ReportFormatter for SummaryFormatter {
    fn format(
        &self,
        records: &[Record],
        summary: &ExecutionSummary,
    ) -> Result<String, PipelineError> {
        Ok(format!(
            "source={} scanned={} emitted={} columns={}\n",
            summary.source,
            summary.rows_scanned,
            summary.rows_emitted,
            collect_columns(records).len()
        ))
    }
}
"""

FILES["crates/pipeline-reporter/src/diagnostic.rs"] = """\
use pipeline_core::PipelineError;

/// Rendered diagnostic view of a pipeline error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticReport {
    pub header: String,
    pub detail: String,
}

/// Renders a PipelineError into a DiagnosticReport.
pub fn render_diagnostic(err: &PipelineError) -> DiagnosticReport {
    DiagnosticReport {
        header: err.to_string(),
        detail: format!("{err:?}"),
    }
}
"""

FILES["crates/pipeline-reporter/src/runner.rs"] = """\
use pipeline_core::{parse_query, PipelineError};
use pipeline_executor::{DataSource, ExecutionSummary, Executor, VecSink};
use pipeline_planner::{DefaultPlanner, Optimizer, Planner, Schema};

use crate::format::ReportFormatter;

/// Complete output of an end-to-end pipeline run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutput {
    pub rendered: String,
    pub summary: ExecutionSummary,
}

/// Orchestrates parsing, planning, optimization, execution, and formatting.
pub struct PipelineRunner {
    planner: DefaultPlanner,
    optimizer: Optimizer,
    executor: Executor,
}

impl Default for PipelineRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl PipelineRunner {
    pub fn new() -> Self {
        Self {
            planner: DefaultPlanner::default(),
            optimizer: Optimizer::default_pipeline(),
            executor: Executor::new(),
        }
    }

    pub fn run<S: DataSource, F: ReportFormatter>(
        &self,
        query: &str,
        schema: &Schema,
        source: &S,
        formatter: &F,
    ) -> Result<RunOutput, PipelineError> {
        let ast = parse_query(query)?;
        let logical = self.planner.plan(&ast, schema)?;
        let optimized = self.optimizer.optimize(logical)?;
        let mut sink = VecSink::new();
        let summary = self.executor.execute(&optimized, source, &mut sink)?;
        let rendered = formatter.format(sink.records(), &summary)?;
        Ok(RunOutput { rendered, summary })
    }
}
"""

FILES["crates/pipeline-reporter/tests/integration_test.rs"] = """\
use pipeline_core::{Record, Value};
use pipeline_executor::MemorySource;
use pipeline_planner::{FieldType, Schema};
use pipeline_reporter::{
    render_diagnostic, CsvFormatter, JsonLinesFormatter, PipelineRunner, TableFormatter,
};

fn build_fixture() -> (Schema, MemorySource) {
    let schema = Schema::new()
        .with_field("service", FieldType::Str)
        .with_field("status", FieldType::Str)
        .with_field("latency_ms", FieldType::Int)
        .with_field("healthy", FieldType::Bool);

    let source = MemorySource::new().with_table(
        "metrics",
        vec![
            Record::new()
                .with_field("service", Value::Str("auth".to_string()))
                .with_field("status", Value::Str("ok".to_string()))
                .with_field("latency_ms", Value::Int(45))
                .with_field("healthy", Value::Bool(true)),
            Record::new()
                .with_field("service", Value::Str("billing".to_string()))
                .with_field("status", Value::Str("err".to_string()))
                .with_field("latency_ms", Value::Int(320))
                .with_field("healthy", Value::Bool(false)),
            Record::new()
                .with_field("service", Value::Str("search".to_string()))
                .with_field("status", Value::Str("ok".to_string()))
                .with_field("latency_ms", Value::Int(120))
                .with_field("healthy", Value::Bool(true)),
        ],
    );
    (schema, source)
}

#[test]
fn integration_table_and_csv_pipeline() {
    let (schema, source) = build_fixture();
    let runner = PipelineRunner::new();
    let query = r#"FROM metrics | WHERE status == "ok" | SORT latency_ms DESC | SELECT service, latency_ms"#;

    let table = runner
        .run(query, &schema, &source, &TableFormatter)
        .expect("table run");
    assert_eq!(table.summary.rows_scanned, 3);
    assert_eq!(table.summary.rows_emitted, 2);
    assert!(table.rendered.contains("search"));
    assert!(table.rendered.contains("auth"));

    let csv = runner
        .run(query, &schema, &source, &CsvFormatter)
        .expect("csv run");
    let lines: Vec<&str> = csv.rendered.lines().collect();
    assert_eq!(lines[0], "latency_ms,service");
    assert_eq!(lines[1], "120,search");
    assert_eq!(lines[2], "45,auth");
}

#[test]
fn integration_json_lines_output() {
    let (schema, source) = build_fixture();
    let runner = PipelineRunner::new();
    let query = r#"FROM metrics | WHERE healthy == false | SELECT service, latency_ms"#;

    let out = runner
        .run(query, &schema, &source, &JsonLinesFormatter)
        .expect("jsonl run");
    assert_eq!(out.rendered.trim(), r#"{"latency_ms":320,"service":"billing"}"#);
}

#[test]
fn integration_error_renders_diagnostic() {
    let (schema, source) = build_fixture();
    let runner = PipelineRunner::new();
    let err = runner
        .run("FROM metrics | WHERE bogus == 1", &schema, &source, &TableFormatter)
        .expect_err("expected validation error");
    let diag = render_diagnostic(&err);
    assert!(diag.header.contains("bogus"));
}
"""


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        full = workspace / rel_path
        full.parent.mkdir(parents=True, exist_ok=True)
        full.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
