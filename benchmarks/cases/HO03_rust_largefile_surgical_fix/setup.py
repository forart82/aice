#!/usr/bin/env python3
"""Materialize the std-only Rust crate `telemetric` for HO03."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


CARGO_TOML = """[package]
name = "telemetric"
version = "0.1.0"
edition = "2021"
description = "Offline telemetry filter query engine and framed binary record codec"

[dependencies]
"""

GITIGNORE = """/target/
Cargo.lock
"""

SRC_LIB_RS = r"""//! `telemetric` — self-contained telemetry filter query engine and binary frame codec.
//!
//! Combines the `TF01` framed binary telemetry protocol ([`codec`]) with a
//! SQL/Lucene-style expression compiler and evaluator ([`query`]).

pub mod codec;
pub mod query;
pub mod record;

use codec::{CodecConfig, CodecError, StreamingFrameDecoder};
use query::{CompiledQuery, QueryError};
use record::Record;

/// Aggregate counters tracked by [`FilterPipeline`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PipelineStats {
    pub frames_decoded: u64,
    pub records_inspected: u64,
    pub records_matched: u64,
}

/// Errors produced while feeding framed bytes through [`FilterPipeline`].
#[derive(Debug)]
pub enum PipelineError {
    Codec(CodecError),
    Query(QueryError),
}

impl std::fmt::Display for PipelineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PipelineError::Codec(e) => write!(f, "codec error: {e}"),
            PipelineError::Query(e) => write!(f, "query error: {e}"),
        }
    }
}

impl std::error::Error for PipelineError {}

impl From<CodecError> for PipelineError {
    fn from(value: CodecError) -> Self {
        PipelineError::Codec(value)
    }
}

impl From<QueryError> for PipelineError {
    fn from(value: QueryError) -> Self {
        PipelineError::Query(value)
    }
}

/// Stateful streaming pipeline that decodes `TF01` binary frames and retains
/// only telemetry records matching a compiled filter expression.
pub struct FilterPipeline {
    decoder: StreamingFrameDecoder,
    query: CompiledQuery,
    stats: PipelineStats,
}

impl FilterPipeline {
    /// Compiles `expression` and initializes a streaming decoder with `config`.
    pub fn new(expression: &str, config: CodecConfig) -> Result<Self, PipelineError> {
        let query = CompiledQuery::compile(expression)?;
        Ok(Self {
            decoder: StreamingFrameDecoder::with_config(config),
            query,
            stats: PipelineStats::default(),
        })
    }

    /// Feeds an arbitrary chunk of framed bytes and returns all newly matched records.
    pub fn ingest_chunk(&mut self, chunk: &[u8]) -> Result<Vec<Record>, PipelineError> {
        self.decoder.feed(chunk);
        let mut matched = Vec::new();
        while let Some(frame) = self.decoder.next_frame()? {
            self.stats.frames_decoded += 1;
            for rec in frame.records {
                self.stats.records_inspected += 1;
                if self.query.matches(&rec)? {
                    self.stats.records_matched += 1;
                    matched.push(rec);
                }
            }
        }
        Ok(matched)
    }

    /// Returns a snapshot of pipeline execution statistics.
    pub fn stats(&self) -> &PipelineStats {
        &self.stats
    }

    /// Returns the number of unread buffered bytes remaining in the decoder.
    pub fn buffered_bytes(&self) -> usize {
        self.decoder.buffered_len()
    }

    /// Returns a reference to the compiled filter query.
    pub fn query(&self) -> &CompiledQuery {
        &self.query
    }
}
"""

SRC_RECORD_RS = r"""//! Core telemetry record and dynamic tag value data model.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;

/// Dynamic scalar or list value stored in telemetry tags and evaluated by queries.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Value>),
}

impl Value {
    /// Returns a human-readable type label for diagnostics.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "string",
            Value::List(_) => "list",
        }
    }

    /// Returns `true` if this value is [`Value::Null`].
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// Coerces numeric values (`Int` or `Float`) into `f64`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::Float(v) => Some(*v),
            _ => None,
        }
    }

    /// Extracts an exact integer value when stored as [`Value::Int`].
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            _ => None,
        }
    }

    /// Extracts a string slice when stored as [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Extracts a boolean when stored as [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Evaluates truthiness according to query semantics.
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0 && !f.is_nan(),
            Value::Str(s) => !s.is_empty(),
            Value::List(items) => !items.is_empty(),
        }
    }

    /// Compares two values for semantic equality, promoting `Int` and `Float`
    /// consistently while avoiding NaN equality hazards.
    pub fn equals(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Int(a), Value::Float(b)) => (*a as f64) == *b,
            (Value::Float(a), Value::Int(b)) => *a == (*b as f64),
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::List(a), Value::List(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.equals(y))
            }
            _ => false,
        }
    }

    /// Compares two ordered values (`Int`, `Float`, or `Str`).
    pub fn partial_compare(&self, other: &Value) -> Option<Ordering> {
        match (self, other) {
            (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
            (Value::Int(a), Value::Float(b)) => (*a as f64).partial_cmp(b),
            (Value::Float(a), Value::Int(b)) => a.partial_cmp(&(*b as f64)),
            (Value::Float(a), Value::Float(b)) => a.partial_cmp(b),
            (Value::Str(a), Value::Str(b)) => Some(a.cmp(b)),
            _ => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "null"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(v) => write!(f, "{v}"),
            Value::Str(s) => write!(f, "{s:?}"),
            Value::List(items) => {
                write!(f, "[")?;
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{item}")?;
                }
                write!(f, "]")
            }
        }
    }
}

/// Structured telemetry event record evaluated by compiled queries and serialized by [`crate::codec`].
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub timestamp_ms: i64,
    pub severity: u8,
    pub service: String,
    pub host: String,
    pub tags: BTreeMap<String, Value>,
    pub metrics: BTreeMap<String, f64>,
}

impl Record {
    /// Creates a new telemetry record with empty tag and metric maps.
    pub fn new(
        timestamp_ms: i64,
        severity: u8,
        service: impl Into<String>,
        host: impl Into<String>,
    ) -> Self {
        Self {
            timestamp_ms,
            severity,
            service: service.into(),
            host: host.into(),
            tags: BTreeMap::new(),
            metrics: BTreeMap::new(),
        }
    }

    /// Attaches a tag key-value pair and returns `self` for builder chaining.
    pub fn with_tag(mut self, key: impl Into<String>, value: Value) -> Self {
        self.tags.insert(key.into(), value);
        self
    }

    /// Attaches a numeric metric and returns `self` for builder chaining.
    pub fn with_metric(mut self, key: impl Into<String>, value: f64) -> Self {
        self.metrics.insert(key.into(), value);
        self
    }

    /// Resolves a dotted field path (`service`, `severity`, `tags.<k>`, `metrics.<k>`)
    /// into a [`Value`], returning [`Value::Null`] if the path is absent.
    pub fn resolve_field(&self, path: &str) -> Value {
        match path {
            "timestamp_ms" | "timestamp" => Value::Int(self.timestamp_ms),
            "severity" => Value::Int(self.severity as i64),
            "service" => Value::Str(self.service.clone()),
            "host" => Value::Str(self.host.clone()),
            _ => {
                if let Some(tag_key) = path.strip_prefix("tags.") {
                    self.tags.get(tag_key).cloned().unwrap_or(Value::Null)
                } else if let Some(metric_key) = path.strip_prefix("metrics.") {
                    self.metrics
                        .get(metric_key)
                        .map(|v| Value::Float(*v))
                        .unwrap_or(Value::Null)
                } else if let Some(v) = self.tags.get(path) {
                    v.clone()
                } else if let Some(v) = self.metrics.get(path) {
                    Value::Float(*v)
                } else {
                    Value::Null
                }
            }
        }
    }

    /// Reports whether `path` is explicitly present and non-null on this record.
    pub fn has_field(&self, path: &str) -> bool {
        match path {
            "timestamp_ms" | "timestamp" | "severity" | "service" | "host" => true,
            _ => {
                if let Some(tag_key) = path.strip_prefix("tags.") {
                    matches!(self.tags.get(tag_key), Some(v) if !v.is_null())
                } else if let Some(metric_key) = path.strip_prefix("metrics.") {
                    self.metrics.contains_key(metric_key)
                } else {
                    matches!(self.tags.get(path), Some(v) if !v.is_null())
                        || self.metrics.contains_key(path)
                }
            }
        }
    }
}
"""

SRC_QUERY_RS = r"""//! Telemetry filter expression lexer, parser, optimizer, and evaluator.
//!
//! Supports comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`, `~=`), logical
//! combinators (`AND`/`&&`, `OR`/`||`, `NOT`/`!`), arithmetic (`+`, `-`, `*`,
//! `/`, `%`), membership (`IN`, `NOT IN`, `BETWEEN`), string predicates
//! (`CONTAINS`, `STARTS_WITH`, `ENDS_WITH`), existence checks (`EXISTS`), and
//! built-in scalar functions.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt;

pub use crate::record::{Record, Value};

/// Byte offset range in the original query source string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// Errors produced during lexing, parsing, or evaluating a filter expression.
#[derive(Debug, Clone, PartialEq)]
pub enum QueryError {
    Lex { span: Span, message: String },
    Parse { span: Span, message: String },
    Eval { message: String },
    UnknownFunction { name: String },
    InvalidArity { name: String, expected: String, actual: usize },
    TypeMismatch { op: String, left: String, right: String },
    DivisionByZero,
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueryError::Lex { span, message } => {
                write!(f, "lex error at {}..{}: {}", span.start, span.end, message)
            }
            QueryError::Parse { span, message } => {
                write!(f, "parse error at {}..{}: {}", span.start, span.end, message)
            }
            QueryError::Eval { message } => write!(f, "evaluation error: {message}"),
            QueryError::UnknownFunction { name } => write!(f, "unknown function '{name}'"),
            QueryError::InvalidArity {
                name,
                expected,
                actual,
            } => write!(
                f,
                "function '{name}' expects {expected} arguments, got {actual}"
            ),
            QueryError::TypeMismatch { op, left, right } => {
                write!(f, "type mismatch for operator '{op}': {left} vs {right}")
            }
            QueryError::DivisionByZero => write!(f, "division by zero"),
        }
    }
}

impl std::error::Error for QueryError {}

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    Ident(String), Int(i64), Float(f64), Str(String),
    True, False, Null, And, Or, Not, In, Between, Contains, Exists,
    Eq, Neq, Lt, Lte, Gt, Gte, GlobMatch,
    Plus, Minus, Star, Slash, Percent,
    LParen, RParen, LBracket, RBracket, Comma, Eof,
}

#[derive(Debug, Clone, PartialEq)]
struct Token {
    kind: TokenKind,
    span: Span,
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
    }

    fn advance(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_whitespace_and_comments(&mut self) {
        loop {
            while let Some(b) = self.peek() {
                if b.is_ascii_whitespace() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.peek() == Some(b'/') && self.peek_next() == Some(b'/') {
                self.pos += 2;
                while let Some(b) = self.peek() {
                    self.pos += 1;
                    if b == b'\n' {
                        break;
                    }
                }
                continue;
            }
            break;
        }
    }

    fn read_string(&mut self, quote: u8) -> Result<Token, QueryError> {
        let start = self.pos;
        self.pos += 1; // consume opening quote
        let mut out = String::new();
        while let Some(b) = self.advance() {
            if b == quote {
                return Ok(Token {
                    kind: TokenKind::Str(out),
                    span: Span::new(start, self.pos),
                });
            }
            if b == b'\\' {
                let esc = self.advance().ok_or_else(|| QueryError::Lex {
                    span: Span::new(start, self.pos),
                    message: "unterminated escape sequence in string literal".to_string(),
                })?;
                match esc {
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    b'\'' => out.push('\''),
                    other => {
                        return Err(QueryError::Lex {
                            span: Span::new(self.pos - 2, self.pos),
                            message: format!("invalid escape sequence '\\{}'", other as char),
                        });
                    }
                }
            } else {
                // Support UTF-8 sequences cleanly
                let ch_start = self.pos - 1;
                let rest = &self.src[ch_start..];
                let ch = rest.chars().next().ok_or_else(|| QueryError::Lex {
                    span: Span::new(ch_start, self.pos),
                    message: "invalid UTF-8 in string literal".to_string(),
                })?;
                self.pos = ch_start + ch.len_utf8();
                out.push(ch);
            }
        }
        Err(QueryError::Lex {
            span: Span::new(start, self.pos),
            message: "unterminated string literal".to_string(),
        })
    }

    fn consume_digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
    }

    fn read_number(&mut self) -> Result<Token, QueryError> {
        let start = self.pos;
        let mut is_float = false;
        self.consume_digits();
        if self.peek() == Some(b'.') && self.peek_next().map_or(false, |b| b.is_ascii_digit()) {
            is_float = true;
            self.pos += 1;
            self.consume_digits();
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            self.consume_digits();
            if self.pos == exp_start {
                return Err(QueryError::Lex {
                    span: Span::new(start, self.pos),
                    message: "malformed floating-point exponent".to_string(),
                });
            }
        }
        let raw = &self.src[start..self.pos];
        let span = Span::new(start, self.pos);
        if is_float {
            let val = raw.parse::<f64>().map_err(|e| QueryError::Lex { span, message: format!("invalid float '{raw}': {e}") })?;
            Ok(Token { kind: TokenKind::Float(val), span })
        } else {
            let val = raw.parse::<i64>().map_err(|e| QueryError::Lex { span, message: format!("invalid integer '{raw}': {e}") })?;
            Ok(Token { kind: TokenKind::Int(val), span })
        }
    }

    fn read_ident_or_keyword(&mut self) -> Token {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-' {
                // Only include '-' inside dotted tag keys if preceded by '.' segment;
                // stop on standalone '-' so `a-b` parses as subtraction `a - b`.
                if b == b'-' {
                    break;
                }
                self.pos += 1;
            } else {
                break;
            }
        }
        let raw = &self.src[start..self.pos];
        let span = Span::new(start, self.pos);
        let kind = match raw.to_ascii_uppercase().as_str() {
            "TRUE" => TokenKind::True,
            "FALSE" => TokenKind::False,
            "NULL" => TokenKind::Null,
            "AND" => TokenKind::And,
            "OR" => TokenKind::Or,
            "NOT" => TokenKind::Not,
            "IN" => TokenKind::In,
            "BETWEEN" => TokenKind::Between,
            "CONTAINS" => TokenKind::Contains,
            "EXISTS" => TokenKind::Exists,
            _ => TokenKind::Ident(raw.to_string()),
        };
        Token { kind, span }
    }

    fn emit_tok(&mut self, len: usize, kind: TokenKind) -> Token {
        let start = self.pos;
        self.pos += len;
        Token { kind, span: Span::new(start, self.pos) }
    }

    fn tokenize(mut self) -> Result<Vec<Token>, QueryError> {
        let mut tokens = Vec::new();
        loop {
            self.skip_whitespace_and_comments();
            let start = self.pos;
            let Some(b) = self.peek() else {
                tokens.push(Token { kind: TokenKind::Eof, span: Span::new(self.pos, self.pos) });
                break;
            };
            let next = self.peek_next();
            let tok = match (b, next) {
                (b'"' | b'\'', _) => self.read_string(b)?,
                (b'0'..=b'9', _) => self.read_number()?,
                (b'a'..=b'z' | b'A'..=b'Z' | b'_', _) => self.read_ident_or_keyword(),
                (b'(', _) => self.emit_tok(1, TokenKind::LParen),
                (b')', _) => self.emit_tok(1, TokenKind::RParen),
                (b'[', _) => self.emit_tok(1, TokenKind::LBracket),
                (b']', _) => self.emit_tok(1, TokenKind::RBracket),
                (b',', _) => self.emit_tok(1, TokenKind::Comma),
                (b'+', _) => self.emit_tok(1, TokenKind::Plus),
                (b'-', _) => self.emit_tok(1, TokenKind::Minus),
                (b'*', _) => self.emit_tok(1, TokenKind::Star),
                (b'/', _) => self.emit_tok(1, TokenKind::Slash),
                (b'%', _) => self.emit_tok(1, TokenKind::Percent),
                (b'=', Some(b'=')) => self.emit_tok(2, TokenKind::Eq),
                (b'!', Some(b'=')) => self.emit_tok(2, TokenKind::Neq),
                (b'!', _) => self.emit_tok(1, TokenKind::Not),
                (b'<', Some(b'=')) => self.emit_tok(2, TokenKind::Lte),
                (b'<', _) => self.emit_tok(1, TokenKind::Lt),
                (b'>', Some(b'=')) => self.emit_tok(2, TokenKind::Gte),
                (b'>', _) => self.emit_tok(1, TokenKind::Gt),
                (b'~', Some(b'=')) => self.emit_tok(2, TokenKind::GlobMatch),
                (b'&', Some(b'&')) => self.emit_tok(2, TokenKind::And),
                (b'|', Some(b'|')) => self.emit_tok(2, TokenKind::Or),
                (other, _) => {
                    return Err(QueryError::Lex {
                        span: Span::new(start, start + 1),
                        message: format!("unexpected character '{}'", other as char),
                    });
                }
            };
            tokens.push(tok);
        }
        Ok(tokens)
    }
}

/// Unary prefix operators supported by filter expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Neg,
}

/// Binary operators supported by filter expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Or, And, Eq, Neq, Lt, Lte, Gt, Gte, GlobMatch, Contains, Add, Sub, Mul, Div, Rem,
}

impl BinaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Or => "OR",
            BinaryOp::And => "AND",
            BinaryOp::Eq => "==",
            BinaryOp::Neq => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Lte => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Gte => ">=",
            BinaryOp::GlobMatch => "~=",
            BinaryOp::Contains => "CONTAINS",
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
        }
    }
}

/// Abstract syntax tree for a compiled telemetry filter query.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Literal(Value),
    Field(String),
    Unary { op: UnaryOp, expr: Box<Expr> },
    Binary { op: BinaryOp, left: Box<Expr>, right: Box<Expr> },
    InList { target: Box<Expr>, items: Vec<Expr>, negated: bool },
    Between { target: Box<Expr>, low: Box<Expr>, high: Box<Expr>, negated: bool },
    Exists(String),
    FuncCall { name: String, args: Vec<Expr> },
}

impl Expr {
    fn binary(op: BinaryOp, left: Expr, right: Expr) -> Self {
        Expr::Binary { op, left: Box::new(left), right: Box::new(right) }
    }

    fn unary(op: UnaryOp, expr: Expr) -> Self {
        Expr::Unary { op, expr: Box::new(expr) }
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn current(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.current().kind
    }

    fn advance(&mut self) -> Token {
        let tok = self.current().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn expect(&mut self, expected: TokenKind, label: &str) -> Result<Token, QueryError> {
        if self.peek_kind() == &expected {
            Ok(self.advance())
        } else {
            let cur = self.current();
            Err(QueryError::Parse {
                span: cur.span,
                message: format!("expected {label}, found {:?}", cur.kind),
            })
        }
    }

    fn parse(mut self) -> Result<Expr, QueryError> {
        let expr = self.parse_or()?;
        if !matches!(self.peek_kind(), TokenKind::Eof) {
            let cur = self.current();
            return Err(QueryError::Parse {
                span: cur.span,
                message: format!("unexpected trailing token {:?}", cur.kind),
            });
        }
        Ok(expr)
    }

    fn parse_or(&mut self) -> Result<Expr, QueryError> {
        let mut left = self.parse_and()?;
        while matches!(self.peek_kind(), TokenKind::Or) {
            self.advance();
            let right = self.parse_and()?;
            left = Expr::binary(BinaryOp::Or, left, right);
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, QueryError> {
        let mut left = self.parse_not()?;
        while matches!(self.peek_kind(), TokenKind::And) {
            self.advance();
            let right = self.parse_not()?;
            left = Expr::binary(BinaryOp::And, left, right);
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<Expr, QueryError> {
        if matches!(self.peek_kind(), TokenKind::Not) {
            self.advance();
            return Ok(Expr::unary(UnaryOp::Not, self.parse_not()?));
        }
        self.parse_comparison()
    }

    fn parse_comparison(&mut self) -> Result<Expr, QueryError> {
        let left = self.parse_additive()?;

        let negated = if matches!(self.peek_kind(), TokenKind::Not)
            && matches!(self.tokens.get(self.pos + 1).map(|t| &t.kind), Some(TokenKind::In | TokenKind::Between))
        {
            self.advance();
            true
        } else {
            false
        };

        if matches!(self.peek_kind(), TokenKind::In) {
            self.advance();
            let items = self.parse_list_items()?;
            return Ok(Expr::InList { target: Box::new(left), items, negated });
        }
        if matches!(self.peek_kind(), TokenKind::Between) {
            self.advance();
            let low = self.parse_additive()?;
            self.expect(TokenKind::And, "'AND' in BETWEEN expression")?;
            let high = self.parse_additive()?;
            return Ok(Expr::Between { target: Box::new(left), low: Box::new(low), high: Box::new(high), negated });
        }

        let op = match self.peek_kind() {
            TokenKind::Eq => Some(BinaryOp::Eq),
            TokenKind::Neq => Some(BinaryOp::Neq),
            TokenKind::Lt => Some(BinaryOp::Lt),
            TokenKind::Lte => Some(BinaryOp::Lte),
            TokenKind::Gt => Some(BinaryOp::Gt),
            TokenKind::Gte => Some(BinaryOp::Gte),
            TokenKind::GlobMatch => Some(BinaryOp::GlobMatch),
            TokenKind::Contains => Some(BinaryOp::Contains),
            _ => None,
        };
        if let Some(op) = op {
            self.advance();
            let right = self.parse_additive()?;
            return Ok(Expr::binary(op, left, right));
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, QueryError> {
        let left = self.parse_multiplicative()?;
        match self.peek_kind() {
            TokenKind::Plus => {
                self.advance();
                let right = self.parse_additive()?;
                Ok(Expr::binary(BinaryOp::Add, left, right))
            }
            TokenKind::Minus => {
                self.advance();
                let right = self.parse_additive()?;
                Ok(Expr::binary(BinaryOp::Sub, left, right))
            }
            _ => Ok(left),
        }
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, QueryError> {
        let left = self.parse_unary()?;
        match self.peek_kind() {
            TokenKind::Star => {
                self.advance();
                let right = self.parse_multiplicative()?;
                Ok(Expr::binary(BinaryOp::Mul, left, right))
            }
            TokenKind::Slash => {
                self.advance();
                let right = self.parse_multiplicative()?;
                Ok(Expr::binary(BinaryOp::Div, left, right))
            }
            TokenKind::Percent => {
                self.advance();
                let right = self.parse_multiplicative()?;
                Ok(Expr::binary(BinaryOp::Rem, left, right))
            }
            _ => Ok(left),
        }
    }

    fn parse_unary(&mut self) -> Result<Expr, QueryError> {
        match self.peek_kind() {
            TokenKind::Minus => {
                self.advance();
                Ok(Expr::unary(UnaryOp::Neg, self.parse_unary()?))
            }
            TokenKind::Plus => {
                self.advance();
                self.parse_unary()
            }
            TokenKind::Not => {
                self.advance();
                Ok(Expr::unary(UnaryOp::Not, self.parse_unary()?))
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, QueryError> {
        let tok = self.current().clone();
        match tok.kind {
            TokenKind::Int(v) => { self.advance(); Ok(Expr::Literal(Value::Int(v))) }
            TokenKind::Float(v) => { self.advance(); Ok(Expr::Literal(Value::Float(v))) }
            TokenKind::Str(s) => { self.advance(); Ok(Expr::Literal(Value::Str(s))) }
            TokenKind::True => { self.advance(); Ok(Expr::Literal(Value::Bool(true))) }
            TokenKind::False => { self.advance(); Ok(Expr::Literal(Value::Bool(false))) }
            TokenKind::Null => { self.advance(); Ok(Expr::Literal(Value::Null)) }
            TokenKind::Exists => {
                self.advance();
                self.expect(TokenKind::LParen, "'(' after EXISTS")?;
                let field_tok = self.advance();
                let field = match field_tok.kind {
                    TokenKind::Ident(name) => name,
                    other => return Err(QueryError::Parse {
                        span: field_tok.span,
                        message: format!("expected field name inside EXISTS(), found {other:?}"),
                    }),
                };
                self.expect(TokenKind::RParen, "')' after EXISTS field")?;
                Ok(Expr::Exists(field))
            }
            TokenKind::Ident(name) => {
                self.advance();
                if matches!(self.peek_kind(), TokenKind::LParen) {
                    self.advance();
                    let mut args = Vec::new();
                    if !matches!(self.peek_kind(), TokenKind::RParen) {
                        loop {
                            args.push(self.parse_or()?);
                            if matches!(self.peek_kind(), TokenKind::Comma) { self.advance(); } else { break; }
                        }
                    }
                    self.expect(TokenKind::RParen, "')' closing function call")?;
                    Ok(Expr::FuncCall { name: name.to_ascii_lowercase(), args })
                } else {
                    Ok(Expr::Field(name))
                }
            }
            TokenKind::LParen => {
                self.advance();
                let expr = self.parse_or()?;
                self.expect(TokenKind::RParen, "')'")?;
                Ok(expr)
            }
            TokenKind::LBracket => {
                let items = self.parse_list_items()?;
                let mut vals = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        Expr::Literal(v) => vals.push(v),
                        _ => return Err(QueryError::Parse {
                            span: tok.span,
                            message: "list literals may only contain literal values".to_string(),
                        }),
                    }
                }
                Ok(Expr::Literal(Value::List(vals)))
            }
            other => Err(QueryError::Parse {
                span: tok.span,
                message: format!("unexpected token {other:?} in expression"),
            }),
        }
    }

    fn parse_list_items(&mut self) -> Result<Vec<Expr>, QueryError> {
        let open = self.current().kind.clone();
        let close = match open {
            TokenKind::LBracket => {
                self.advance();
                TokenKind::RBracket
            }
            TokenKind::LParen => {
                self.advance();
                TokenKind::RParen
            }
            _ => {
                return Err(QueryError::Parse {
                    span: self.current().span,
                    message: "expected '[' or '(' to start list".to_string(),
                });
            }
        };

        let mut items = Vec::new();
        if self.peek_kind() != &close {
            loop {
                items.push(self.parse_additive()?);
                if matches!(self.peek_kind(), TokenKind::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
        }
        self.expect(close, "closing list delimiter")?;
        Ok(items)
    }
}

/// Formats an [`Expr`] back into a canonical, explicitly parenthesized string.
pub fn format_expr(expr: &Expr) -> String {
    match expr {
        Expr::Literal(v) => v.to_string(),
        Expr::Field(name) => name.clone(),
        Expr::Unary { op, expr } => match op {
            UnaryOp::Not => format!("(NOT {})", format_expr(expr)),
            UnaryOp::Neg => format!("(-{})", format_expr(expr)),
        },
        Expr::Binary { op, left, right } => {
            format!("({} {} {})", format_expr(left), op.symbol(), format_expr(right))
        }
        Expr::InList {
            target,
            items,
            negated,
        } => {
            let kw = if *negated { "NOT IN" } else { "IN" };
            let rendered: Vec<String> = items.iter().map(format_expr).collect();
            format!("({} {} [{}])", format_expr(target), kw, rendered.join(", "))
        }
        Expr::Between {
            target,
            low,
            high,
            negated,
        } => {
            let kw = if *negated { "NOT BETWEEN" } else { "BETWEEN" };
            format!(
                "({} {} {} AND {})",
                format_expr(target),
                kw,
                format_expr(low),
                format_expr(high)
            )
        }
        Expr::Exists(field) => format!("EXISTS({field})"),
        Expr::FuncCall { name, args } => {
            let rendered: Vec<String> = args.iter().map(format_expr).collect();
            format!("{}({})", name, rendered.join(", "))
        }
    }
}

/// Collects all distinct telemetry field paths referenced by `expr`.
pub fn referenced_fields(expr: &Expr) -> BTreeSet<String> {
    fn walk(e: &Expr, acc: &mut BTreeSet<String>) {
        match e {
            Expr::Literal(_) => {}
            Expr::Field(name) | Expr::Exists(name) => {
                acc.insert(name.clone());
            }
            Expr::Unary { expr, .. } => walk(expr, acc),
            Expr::Binary { left, right, .. } => {
                walk(left, acc);
                walk(right, acc);
            }
            Expr::InList { target, items, .. } => {
                walk(target, acc);
                for it in items {
                    walk(it, acc);
                }
            }
            Expr::Between {
                target, low, high, ..
            } => {
                walk(target, acc);
                walk(low, acc);
                walk(high, acc);
            }
            Expr::FuncCall { args, .. } => {
                for a in args {
                    walk(a, acc);
                }
            }
        }
    }
    let mut set = BTreeSet::new();
    walk(expr, &mut set);
    set
}

/// Performs safe constant folding on pure literal sub-expressions.
pub fn fold_constants(expr: Expr) -> Expr {
    let dummy = Record::new(0, 0, "", "");
    match expr {
        Expr::Unary { op, expr } => {
            let folded = fold_constants(*expr);
            let node = Expr::Unary { op, expr: Box::new(folded) };
            if let Expr::Unary { expr: inner, .. } = &node {
                if matches!(inner.as_ref(), Expr::Literal(_)) {
                    if let Ok(val) = eval_expr(&node, &dummy) {
                        return Expr::Literal(val);
                    }
                }
            }
            node
        }
        Expr::Binary { op, left, right } => {
            let l = fold_constants(*left);
            let r = fold_constants(*right);
            let is_lit = matches!(l, Expr::Literal(_)) && matches!(r, Expr::Literal(_));
            let node = Expr::Binary { op, left: Box::new(l), right: Box::new(r) };
            if is_lit {
                if let Ok(val) = eval_expr(&node, &dummy) {
                    return Expr::Literal(val);
                }
            }
            node
        }
        Expr::InList { target, items, negated } => Expr::InList {
            target: Box::new(fold_constants(*target)),
            items: items.into_iter().map(fold_constants).collect(),
            negated,
        },
        Expr::Between { target, low, high, negated } => Expr::Between {
            target: Box::new(fold_constants(*target)),
            low: Box::new(fold_constants(*low)),
            high: Box::new(fold_constants(*high)),
            negated,
        },
        Expr::FuncCall { name, args } => Expr::FuncCall {
            name,
            args: args.into_iter().map(fold_constants).collect(),
        },
        other => other,
    }
}

/// Compiled telemetry filter query ready for repeated evaluation against records.
#[derive(Debug, Clone)]
pub struct CompiledQuery {
    source: String,
    expr: Expr,
    fields: BTreeSet<String>,
}

impl CompiledQuery {
    /// Lexes and parses a filter expression into a [`CompiledQuery`].
    pub fn compile(source: &str) -> Result<Self, QueryError> {
        let tokens = Lexer::new(source).tokenize()?;
        let expr = Parser::new(tokens).parse()?;
        let fields = referenced_fields(&expr);
        Ok(Self {
            source: source.to_string(),
            expr,
            fields,
        })
    }

    /// Compiles and applies constant-folding optimizations to the AST.
    pub fn compile_optimized(source: &str) -> Result<Self, QueryError> {
        let compiled = Self::compile(source)?;
        let optimized = fold_constants(compiled.expr);
        let fields = referenced_fields(&optimized);
        Ok(Self {
            source: compiled.source,
            expr: optimized,
            fields,
        })
    }

    /// Returns the original source query string.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Returns a reference to the parsed AST root.
    pub fn expr(&self) -> &Expr {
        &self.expr
    }

    /// Returns the set of field paths referenced by this query.
    pub fn fields(&self) -> &BTreeSet<String> {
        &self.fields
    }

    /// Evaluates the expression against `record` and returns the resulting [`Value`].
    pub fn evaluate(&self, record: &Record) -> Result<Value, QueryError> {
        eval_expr(&self.expr, record)
    }

    /// Evaluates the expression as a boolean predicate against `record`.
    pub fn matches(&self, record: &Record) -> Result<bool, QueryError> {
        Ok(eval_expr(&self.expr, record)?.is_truthy())
    }
}

/// Evaluates an AST [`Expr`] against a single telemetry [`Record`].
pub fn eval_expr(expr: &Expr, record: &Record) -> Result<Value, QueryError> {
    match expr {
        Expr::Literal(v) => Ok(v.clone()),
        Expr::Field(path) => Ok(record.resolve_field(path)),
        Expr::Exists(path) => Ok(Value::Bool(record.has_field(path))),
        Expr::Unary { op, expr } => eval_unary(*op, expr, record),
        Expr::Binary { op, left, right } => eval_binary(*op, left, right, record),
        Expr::InList {
            target,
            items,
            negated,
        } => eval_in_list(target, items, *negated, record),
        Expr::Between {
            target,
            low,
            high,
            negated,
        } => eval_between(target, low, high, *negated, record),
        Expr::FuncCall { name, args } => eval_function(name, args, record),
    }
}

fn eval_unary(op: UnaryOp, inner: &Expr, record: &Record) -> Result<Value, QueryError> {
    let val = eval_expr(inner, record)?;
    match op {
        UnaryOp::Not => Ok(Value::Bool(!val.is_truthy())),
        UnaryOp::Neg => match val {
            Value::Int(i) => Ok(Value::Int(i.wrapping_neg())),
            Value::Float(f) => Ok(Value::Float(-f)),
            other => Err(QueryError::TypeMismatch {
                op: "-".to_string(),
                left: other.type_name().to_string(),
                right: "number".to_string(),
            }),
        },
    }
}

fn eval_binary(
    op: BinaryOp,
    left: &Expr,
    right: &Expr,
    record: &Record,
) -> Result<Value, QueryError> {
    // Short-circuit boolean operators
    if op == BinaryOp::And {
        let lv = eval_expr(left, record)?;
        if !lv.is_truthy() {
            return Ok(Value::Bool(false));
        }
        return Ok(Value::Bool(eval_expr(right, record)?.is_truthy()));
    }
    if op == BinaryOp::Or {
        let lv = eval_expr(left, record)?;
        if lv.is_truthy() {
            return Ok(Value::Bool(true));
        }
        return Ok(Value::Bool(eval_expr(right, record)?.is_truthy()));
    }

    let lv = eval_expr(left, record)?;
    let rv = eval_expr(right, record)?;

    match op {
        BinaryOp::Eq => Ok(Value::Bool(lv.equals(&rv))),
        BinaryOp::Neq => Ok(Value::Bool(!lv.equals(&rv))),
        BinaryOp::Lt | BinaryOp::Lte | BinaryOp::Gt | BinaryOp::Gte => {
            if lv.is_null() || rv.is_null() {
                return Ok(Value::Bool(false));
            }
            let ord = lv.partial_compare(&rv).ok_or_else(|| QueryError::TypeMismatch {
                op: op.symbol().to_string(),
                left: lv.type_name().to_string(),
                right: rv.type_name().to_string(),
            })?;
            let matched = match op {
                BinaryOp::Lt => ord == Ordering::Less,
                BinaryOp::Lte => ord != Ordering::Greater,
                BinaryOp::Gt => ord == Ordering::Greater,
                BinaryOp::Gte => ord != Ordering::Less,
                _ => unreachable!(),
            };
            Ok(Value::Bool(matched))
        }
        BinaryOp::GlobMatch => match (lv.as_str(), rv.as_str()) {
            (Some(text), Some(pattern)) => Ok(Value::Bool(match_glob(pattern, text))),
            _ => Ok(Value::Bool(false)),
        },
        BinaryOp::Contains => match (lv.as_str(), rv.as_str()) {
            (Some(hay), Some(needle)) => Ok(Value::Bool(hay.contains(needle))),
            _ => match &lv {
                Value::List(items) => Ok(Value::Bool(items.iter().any(|it| it.equals(&rv)))),
                _ => Ok(Value::Bool(false)),
            },
        },
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
            eval_arithmetic(op, &lv, &rv)
        }
        BinaryOp::And | BinaryOp::Or => unreachable!(),
    }
}

fn eval_arithmetic(op: BinaryOp, lv: &Value, rv: &Value) -> Result<Value, QueryError> {
    if op == BinaryOp::Add {
        if let (Value::Str(a), Value::Str(b)) = (lv, rv) {
            return Ok(Value::Str(format!("{a}{b}")));
        }
    }
    if let (Value::Int(a), Value::Int(b)) = (lv, rv) {
        return match op {
            BinaryOp::Add => Ok(Value::Int(a.wrapping_add(*b))),
            BinaryOp::Sub => Ok(Value::Int(a.wrapping_sub(*b))),
            BinaryOp::Mul => Ok(Value::Int(a.wrapping_mul(*b))),
            BinaryOp::Div if *b == 0 => Err(QueryError::DivisionByZero),
            BinaryOp::Div => Ok(Value::Int(a / b)),
            BinaryOp::Rem if *b == 0 => Err(QueryError::DivisionByZero),
            BinaryOp::Rem => Ok(Value::Int(a % b)),
            _ => unreachable!(),
        };
    }
    let (Some(a), Some(b)) = (lv.as_f64(), rv.as_f64()) else {
        return Err(QueryError::TypeMismatch {
            op: op.symbol().to_string(),
            left: lv.type_name().to_string(),
            right: rv.type_name().to_string(),
        });
    };
    match op {
        BinaryOp::Add => Ok(Value::Float(a + b)),
        BinaryOp::Sub => Ok(Value::Float(a - b)),
        BinaryOp::Mul => Ok(Value::Float(a * b)),
        BinaryOp::Div if b == 0.0 => Err(QueryError::DivisionByZero),
        BinaryOp::Div => Ok(Value::Float(a / b)),
        BinaryOp::Rem if b == 0.0 => Err(QueryError::DivisionByZero),
        BinaryOp::Rem => Ok(Value::Float(a % b)),
        _ => unreachable!(),
    }
}

fn eval_in_list(
    target: &Expr,
    items: &[Expr],
    negated: bool,
    record: &Record,
) -> Result<Value, QueryError> {
    let tv = eval_expr(target, record)?;
    let mut found = false;
    for item in items {
        let iv = eval_expr(item, record)?;
        if tv.equals(&iv) {
            found = true;
            break;
        }
    }
    Ok(Value::Bool(if negated { !found } else { found }))
}

fn eval_between(
    target: &Expr,
    low: &Expr,
    high: &Expr,
    negated: bool,
    record: &Record,
) -> Result<Value, QueryError> {
    let tv = eval_expr(target, record)?;
    let lv = eval_expr(low, record)?;
    let hv = eval_expr(high, record)?;
    if tv.is_null() || lv.is_null() || hv.is_null() {
        return Ok(Value::Bool(false));
    }
    let ge_low = tv
        .partial_compare(&lv)
        .map(|o| o != Ordering::Less)
        .ok_or_else(|| QueryError::TypeMismatch {
            op: "BETWEEN".to_string(),
            left: tv.type_name().to_string(),
            right: lv.type_name().to_string(),
        })?;
    let le_high = tv
        .partial_compare(&hv)
        .map(|o| o != Ordering::Greater)
        .ok_or_else(|| QueryError::TypeMismatch {
            op: "BETWEEN".to_string(),
            left: tv.type_name().to_string(),
            right: hv.type_name().to_string(),
        })?;
    let in_range = ge_low && le_high;
    Ok(Value::Bool(if negated { !in_range } else { in_range }))
}

fn eval_function(name: &str, args: &[Expr], record: &Record) -> Result<Value, QueryError> {
    let mut vals = Vec::with_capacity(args.len());
    for arg in args {
        vals.push(eval_expr(arg, record)?);
    }

    match name {
        "lower" => {
            require_arity(name, 1, vals.len())?;
            match &vals[0] {
                Value::Str(s) => Ok(Value::Str(s.to_lowercase())),
                Value::Null => Ok(Value::Null),
                other => Err(QueryError::Eval { message: format!("lower() expects string, got {}", other.type_name()) }),
            }
        }
        "upper" => {
            require_arity(name, 1, vals.len())?;
            match &vals[0] {
                Value::Str(s) => Ok(Value::Str(s.to_uppercase())),
                Value::Null => Ok(Value::Null),
                other => Err(QueryError::Eval { message: format!("upper() expects string, got {}", other.type_name()) }),
            }
        }
        "len" => {
            require_arity(name, 1, vals.len())?;
            match &vals[0] {
                Value::Str(s) => Ok(Value::Int(s.chars().count() as i64)),
                Value::List(items) => Ok(Value::Int(items.len() as i64)),
                Value::Null => Ok(Value::Int(0)),
                other => Err(QueryError::Eval { message: format!("len() expects string or list, got {}", other.type_name()) }),
            }
        }
        "abs" => {
            require_arity(name, 1, vals.len())?;
            match &vals[0] {
                Value::Int(i) => Ok(Value::Int(i.wrapping_abs())),
                Value::Float(f) => Ok(Value::Float(f.abs())),
                other => Err(QueryError::Eval { message: format!("abs() expects number, got {}", other.type_name()) }),
            }
        }
        "round" => {
            require_arity(name, 1, vals.len())?;
            match &vals[0] {
                Value::Int(i) => Ok(Value::Int(*i)),
                Value::Float(f) => Ok(Value::Int(f.round() as i64)),
                other => Err(QueryError::Eval { message: format!("round() expects number, got {}", other.type_name()) }),
            }
        }
        "coalesce" => {
            if vals.is_empty() {
                return Err(QueryError::InvalidArity { name: name.to_string(), expected: ">= 1".to_string(), actual: 0 });
            }
            Ok(vals.into_iter().find(|v| !v.is_null()).unwrap_or(Value::Null))
        }
        _ => Err(QueryError::UnknownFunction { name: name.to_string() }),
    }
}

fn require_arity(name: &str, expected: usize, actual: usize) -> Result<(), QueryError> {
    if expected == actual {
        Ok(())
    } else {
        Err(QueryError::InvalidArity {
            name: name.to_string(),
            expected: expected.to_string(),
            actual,
        })
    }
}

/// Matches `text` against a wildcard `pattern` supporting `*` (any sequence of
/// characters) and `?` (any single character).
pub fn match_glob(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    let mut pi = 0usize;
    let mut ti = 0usize;

    while pi < pat.len() {
        match pat[pi] {
            '*' => {
                while pi < pat.len() && pat[pi] == '*' {
                    pi += 1;
                }
                if pi == pat.len() {
                    return true;
                }
                // Advance until the next literal/wildcard token matches
                while ti < txt.len() && pat[pi] != '?' && txt[ti] != pat[pi] {
                    ti += 1;
                }
                if ti == txt.len() {
                    return false;
                }
            }
            '?' => {
                if ti >= txt.len() {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
            ch => {
                if ti >= txt.len() || txt[ti] != ch {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
        }
    }

    ti == txt.len()
}
"""

SRC_CODEC_RS = r"""//! Binary `TF01` telemetry frame protocol codec and streaming decoder.
//!
//! ## Wire Layout
//! - Bytes `0..4`: ASCII magic `b"TF01"`
//! - Byte  `4`: flags (`bit 0` = RLE compressed payload, `bit 1` = CRC-32 trailer present)
//! - Bytes `5..9`: big-endian `u32` sequence number
//! - Bytes `9..13`: big-endian `u32` payload byte length `N`
//! - Bytes `13..13+N`: encoded record batch (raw or RLE-compressed)
//! - Optional bytes `13+N..17+N`: big-endian `u32` IEEE 802.3 CRC-32 over header + payload

use std::collections::BTreeMap;
use std::fmt;

use crate::record::{Record, Value};

/// Four-byte frame magic prefix (`TF01`).
pub const MAGIC: [u8; 4] = *b"TF01";

/// Fixed binary frame header size in bytes.
pub const HEADER_LEN: usize = 13;

/// Size of the optional IEEE CRC-32 checksum trailer in bytes.
pub const CHECKSUM_LEN: usize = 4;

/// Flag indicating payload bytes are RLE-compressed.
pub const FLAG_COMPRESSED: u8 = 0x01;

/// Flag indicating a 4-byte CRC-32 trailer follows the payload.
pub const FLAG_CHECKSUM: u8 = 0x02;

/// Reserved flag bits that must be zero in protocol version 1.
pub const FLAG_RESERVED_MASK: u8 = 0xFC;

/// Escape sentinel byte used by the internal RLE byte compressor.
const RLE_ESCAPE: u8 = 0xFF;

/// Maximum allowed nesting depth for encoded [`Value::List`] values.
const MAX_VALUE_DEPTH: usize = 16;

/// Value tag discriminants in the binary record format.
const TAG_NULL: u8 = 0;
const TAG_BOOL_FALSE: u8 = 1;
const TAG_BOOL_TRUE: u8 = 2;
const TAG_INT: u8 = 3;
const TAG_FLOAT: u8 = 4;
const TAG_STR: u8 = 5;
const TAG_LIST: u8 = 6;

/// Errors produced during binary telemetry framing or record decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    UnexpectedEof,
    InvalidMagic([u8; 4]),
    ReservedFlags(u8),
    FrameTooLarge { len: usize, max: usize },
    ChecksumMismatch { expected: u32, actual: u32 },
    InvalidVarint,
    InvalidUtf8,
    InvalidValueTag(u8),
    NestingTooDeep,
    CorruptCompression(String),
    RecordLimitExceeded { count: usize, max: usize },
    TrailingBytes(usize),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodecError::UnexpectedEof => write!(f, "unexpected end of input buffer"),
            CodecError::InvalidMagic(m) => write!(f, "invalid frame magic: {m:?}"),
            CodecError::ReservedFlags(fl) => write!(f, "reserved flag bits set: 0x{fl:02x}"),
            CodecError::FrameTooLarge { len, max } => {
                write!(f, "frame payload size {len} exceeds configured limit {max}")
            }
            CodecError::ChecksumMismatch { expected, actual } => write!(
                f,
                "CRC-32 checksum mismatch: expected 0x{expected:08x}, computed 0x{actual:08x}"
            ),
            CodecError::InvalidVarint => write!(f, "malformed LEB128 varint"),
            CodecError::InvalidUtf8 => write!(f, "invalid UTF-8 string payload"),
            CodecError::InvalidValueTag(t) => write!(f, "unknown value type tag 0x{t:02x}"),
            CodecError::NestingTooDeep => write!(f, "value list nesting depth exceeded"),
            CodecError::CorruptCompression(msg) => write!(f, "corrupt RLE stream: {msg}"),
            CodecError::RecordLimitExceeded { count, max } => {
                write!(f, "record batch count {count} exceeds limit {max}")
            }
            CodecError::TrailingBytes(n) => write!(f, "{n} unexpected trailing bytes in payload"),
        }
    }
}

impl std::error::Error for CodecError {}

/// Runtime limits and wire options shared by [`FrameEncoder`] and [`StreamingFrameDecoder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecConfig {
    pub max_frame_size: usize,
    pub max_records_per_frame: usize,
    pub compress_threshold: usize,
    pub include_checksum: bool,
    pub verify_checksum: bool,
}

impl Default for CodecConfig {
    fn default() -> Self {
        Self {
            max_frame_size: 1024 * 1024,
            max_records_per_frame: 4096,
            compress_threshold: 128,
            include_checksum: true,
            verify_checksum: true,
        }
    }
}

impl CodecConfig {
    pub fn with_max_frame_size(mut self, bytes: usize) -> Self {
        self.max_frame_size = bytes;
        self
    }

    pub fn with_max_records(mut self, count: usize) -> Self {
        self.max_records_per_frame = count;
        self
    }

    pub fn with_compress_threshold(mut self, bytes: usize) -> Self {
        self.compress_threshold = bytes;
        self
    }

    pub fn with_checksum(mut self, enabled: bool) -> Self {
        self.include_checksum = enabled;
        self.verify_checksum = enabled;
        self
    }
}

/// Decoded frame header flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameFlags {
    pub compressed: bool,
    pub checksum: bool,
}

impl FrameFlags {
    pub fn from_byte(raw: u8) -> Result<Self, CodecError> {
        if raw & FLAG_RESERVED_MASK != 0 {
            return Err(CodecError::ReservedFlags(raw));
        }
        Ok(Self {
            compressed: (raw & FLAG_COMPRESSED) != 0,
            checksum: (raw & FLAG_CHECKSUM) != 0,
        })
    }

    pub fn to_byte(self) -> u8 {
        let mut b = 0u8;
        if self.compressed {
            b |= FLAG_COMPRESSED;
        }
        if self.checksum {
            b |= FLAG_CHECKSUM;
        }
        b
    }
}

/// Parsed `TF01` frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub flags: FrameFlags,
    pub sequence: u32,
    pub payload_len: u32,
}

impl FrameHeader {
    /// Serializes the header into a fixed 13-byte array.
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&MAGIC);
        out[4] = self.flags.to_byte();
        out[5..9].copy_from_slice(&self.sequence.to_be_bytes());
        out[9..13].copy_from_slice(&self.payload_len.to_be_bytes());
        out
    }

    /// Parses a 13-byte header prefix and validates magic bytes and flag bits.
    pub fn decode(bytes: &[u8]) -> Result<Self, CodecError> {
        if bytes.len() < HEADER_LEN {
            return Err(CodecError::UnexpectedEof);
        }
        let magic: [u8; 4] = bytes[0..4].try_into().unwrap();
        if magic != MAGIC {
            return Err(CodecError::InvalidMagic(magic));
        }
        let flags = FrameFlags::from_byte(bytes[4])?;
        let sequence = u32::from_be_bytes(bytes[5..9].try_into().unwrap());
        let payload_len = u32::from_be_bytes(bytes[9..13].try_into().unwrap());
        Ok(Self {
            flags,
            sequence,
            payload_len,
        })
    }

    /// Returns the number of checksum trailer bytes expected after the payload.
    pub fn trailer_len(&self) -> usize {
        if self.flags.checksum {
            CHECKSUM_LEN
        } else {
            0
        }
    }
}

/// Decoded telemetry frame containing its metadata and batch of [`Record`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub sequence: u32,
    pub compressed: bool,
    pub checksum_verified: bool,
    pub records: Vec<Record>,
}

/// Operational statistics maintained by [`StreamingFrameDecoder`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecoderStats {
    pub frames_decoded: u64,
    pub compressed_frames: u64,
    pub records_decoded: u64,
    pub bytes_consumed: u64,
}

/// IEEE 802.3 reversed polynomial used for CRC-32 frame checksums.
const CRC32_POLY: u32 = 0xEDB8_8320;

const fn build_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ CRC32_POLY;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

static CRC32_TABLE: [u32; 256] = build_crc32_table();

/// Incremental IEEE 802.3 CRC-32 hasher.
#[derive(Debug, Clone)]
pub struct Crc32Hasher {
    state: u32,
}

impl Crc32Hasher {
    pub fn new() -> Self {
        Self { state: 0xFFFF_FFFF }
    }

    pub fn update(&mut self, data: &[u8]) {
        let mut crc = self.state;
        for &byte in data {
            let idx = ((crc ^ (byte as u32)) & 0xFF) as usize;
            crc = (crc >> 8) ^ CRC32_TABLE[idx];
        }
        self.state = crc;
    }

    pub fn finalize(&self) -> u32 {
        !self.state
    }
}

impl Default for Crc32Hasher {
    fn default() -> Self {
        Self::new()
    }
}

/// Computes the IEEE 802.3 CRC-32 digest of `data`.
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut h = Crc32Hasher::new();
    h.update(data);
    h.finalize()
}

/// Encodes an unsigned 64-bit integer using unsigned LEB128 varint format.
pub fn encode_uvarint(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

/// Decodes an unsigned LEB128 varint from `buf`, returning `(value, bytes_read)`.
pub fn decode_uvarint(buf: &[u8]) -> Result<(u64, usize), CodecError> {
    let mut result = 0u64;
    let mut shift = 0u32;
    for (idx, &byte) in buf.iter().enumerate() {
        if idx >= 10 {
            return Err(CodecError::InvalidVarint);
        }
        if idx == 9 && byte > 1 {
            return Err(CodecError::InvalidVarint);
        }
        result |= ((byte & 0x7F) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Ok((result, idx + 1));
        }
        shift += 7;
    }
    Err(CodecError::UnexpectedEof)
}

/// Encodes a signed 64-bit integer using ZigZag + LEB128 varint encoding.
pub fn encode_svarint(value: i64, out: &mut Vec<u8>) {
    let zigzag = ((value << 1) ^ (value >> 63)) as u64;
    encode_uvarint(zigzag, out);
}

/// Decodes a ZigZag + LEB128 signed 64-bit integer, returning `(value, bytes_read)`.
pub fn decode_svarint(buf: &[u8]) -> Result<(i64, usize), CodecError> {
    let (u, read) = decode_uvarint(buf)?;
    let signed = ((u >> 1) as i64) ^ -((u & 1) as i64);
    Ok((signed, read))
}

/// Compresses a byte slice using a self-framed escape-coded run-length codec.
///
/// Format:
/// - Literal byte `b != 0xFF` -> `[b]`
/// - Single/double literal `0xFF` -> `[0xFF, 0x00]` (represents one literal `0xFF`)
/// - Run of `count` (`3..=255`) identical bytes `b` -> `[0xFF, count, b]`
pub fn rle_compress(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        let b = input[i];
        let mut run = 1usize;
        while i + run < input.len() && input[i + run] == b && run < 255 {
            run += 1;
        }
        if run >= 4 || (b == RLE_ESCAPE && run >= 3) {
            out.push(RLE_ESCAPE);
            out.push(run as u8);
            out.push(b);
            i += run;
        } else {
            for _ in 0..run {
                if b == RLE_ESCAPE {
                    out.push(RLE_ESCAPE);
                    out.push(0);
                } else {
                    out.push(b);
                }
            }
            i += run;
        }
    }
    out
}

/// Decompresses an RLE byte stream while enforcing a `max_output` byte cap.
pub fn rle_decompress(input: &[u8], max_output: usize) -> Result<Vec<u8>, CodecError> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < input.len() {
        let b = input[i];
        i += 1;
        if b != RLE_ESCAPE {
            if out.len() + 1 > max_output {
                return Err(CodecError::FrameTooLarge {
                    len: out.len() + 1,
                    max: max_output,
                });
            }
            out.push(b);
        } else {
            if i >= input.len() {
                return Err(CodecError::CorruptCompression(
                    "truncated escape sequence".to_string(),
                ));
            }
            let count = input[i] as usize;
            i += 1;
            if count == 0 {
                if out.len() + 1 > max_output {
                    return Err(CodecError::FrameTooLarge {
                        len: out.len() + 1,
                        max: max_output,
                    });
                }
                out.push(RLE_ESCAPE);
            } else {
                if i >= input.len() {
                    return Err(CodecError::CorruptCompression(
                        "missing run byte after count".to_string(),
                    ));
                }
                let val = input[i];
                i += 1;
                if out.len() + count > max_output {
                    return Err(CodecError::FrameTooLarge {
                        len: out.len() + count,
                        max: max_output,
                    });
                }
                out.resize(out.len() + count, val);
            }
        }
    }
    Ok(out)
}

/// Cursor-based binary writer for encoding telemetry records.
struct ByteWriter {
    buf: Vec<u8>,
}

impl ByteWriter {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(256),
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn write_f64_be(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_bits().to_be_bytes());
    }

    fn write_uvarint(&mut self, v: u64) {
        encode_uvarint(v, &mut self.buf);
    }

    fn write_svarint(&mut self, v: i64) {
        encode_svarint(v, &mut self.buf);
    }

    fn write_str(&mut self, s: &str) {
        self.write_uvarint(s.len() as u64);
        self.buf.extend_from_slice(s.as_bytes());
    }

    fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

/// Bounds-checked binary cursor for decoding telemetry records.
struct ByteReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_u8(&mut self) -> Result<u8, CodecError> {
        if self.pos >= self.buf.len() {
            return Err(CodecError::UnexpectedEof);
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_exact(&mut self, len: usize) -> Result<&'a [u8], CodecError> {
        if self.remaining() < len {
            return Err(CodecError::UnexpectedEof);
        }
        let slice = &self.buf[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn read_f64_be(&mut self) -> Result<f64, CodecError> {
        let bytes = self.read_exact(8)?;
        let bits = u64::from_be_bytes(bytes.try_into().unwrap());
        Ok(f64::from_bits(bits))
    }

    fn read_uvarint(&mut self) -> Result<u64, CodecError> {
        let (val, read) = decode_uvarint(&self.buf[self.pos..])?;
        self.pos += read;
        Ok(val)
    }

    fn read_svarint(&mut self) -> Result<i64, CodecError> {
        let (val, read) = decode_svarint(&self.buf[self.pos..])?;
        self.pos += read;
        Ok(val)
    }

    fn read_str(&mut self) -> Result<String, CodecError> {
        let len = self.read_uvarint()? as usize;
        let bytes = self.read_exact(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_string())
            .map_err(|_| CodecError::InvalidUtf8)
    }
}

fn encode_value(writer: &mut ByteWriter, val: &Value, depth: usize) -> Result<(), CodecError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(CodecError::NestingTooDeep);
    }
    match val {
        Value::Null => writer.write_u8(TAG_NULL),
        Value::Bool(false) => writer.write_u8(TAG_BOOL_FALSE),
        Value::Bool(true) => writer.write_u8(TAG_BOOL_TRUE),
        Value::Int(i) => {
            writer.write_u8(TAG_INT);
            writer.write_svarint(*i);
        }
        Value::Float(f) => {
            writer.write_u8(TAG_FLOAT);
            writer.write_f64_be(*f);
        }
        Value::Str(s) => {
            writer.write_u8(TAG_STR);
            writer.write_str(s);
        }
        Value::List(items) => {
            writer.write_u8(TAG_LIST);
            writer.write_uvarint(items.len() as u64);
            for item in items {
                encode_value(writer, item, depth + 1)?;
            }
        }
    }
    Ok(())
}

fn decode_value(reader: &mut ByteReader<'_>, depth: usize) -> Result<Value, CodecError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(CodecError::NestingTooDeep);
    }
    match reader.read_u8()? {
        TAG_NULL => Ok(Value::Null),
        TAG_BOOL_FALSE => Ok(Value::Bool(false)),
        TAG_BOOL_TRUE => Ok(Value::Bool(true)),
        TAG_INT => Ok(Value::Int(reader.read_svarint()?)),
        TAG_FLOAT => Ok(Value::Float(reader.read_f64_be()?)),
        TAG_STR => Ok(Value::Str(reader.read_str()?)),
        TAG_LIST => {
            let count = reader.read_uvarint()? as usize;
            let mut items = Vec::with_capacity(count.min(256));
            for _ in 0..count {
                items.push(decode_value(reader, depth + 1)?);
            }
            Ok(Value::List(items))
        }
        other => Err(CodecError::InvalidValueTag(other)),
    }
}

fn encode_record(writer: &mut ByteWriter, rec: &Record) -> Result<(), CodecError> {
    writer.write_svarint(rec.timestamp_ms);
    writer.write_u8(rec.severity);
    writer.write_str(&rec.service);
    writer.write_str(&rec.host);

    writer.write_uvarint(rec.tags.len() as u64);
    for (k, v) in &rec.tags {
        writer.write_str(k);
        encode_value(writer, v, 0)?;
    }

    writer.write_uvarint(rec.metrics.len() as u64);
    for (k, &v) in &rec.metrics {
        writer.write_str(k);
        writer.write_f64_be(v);
    }
    Ok(())
}

fn decode_record(reader: &mut ByteReader<'_>) -> Result<Record, CodecError> {
    let timestamp_ms = reader.read_svarint()?;
    let severity = reader.read_u8()?;
    let service = reader.read_str()?;
    let host = reader.read_str()?;

    let tag_count = reader.read_uvarint()? as usize;
    let mut tags = BTreeMap::new();
    for _ in 0..tag_count {
        let k = reader.read_str()?;
        let v = decode_value(reader, 0)?;
        tags.insert(k, v);
    }

    let metric_count = reader.read_uvarint()? as usize;
    let mut metrics = BTreeMap::new();
    for _ in 0..metric_count {
        let k = reader.read_str()?;
        let v = reader.read_f64_be()?;
        metrics.insert(k, v);
    }

    Ok(Record {
        timestamp_ms,
        severity,
        service,
        host,
        tags,
        metrics,
    })
}

/// Encodes a slice of telemetry records into a length-prefixed binary batch.
pub fn encode_record_batch(records: &[Record]) -> Result<Vec<u8>, CodecError> {
    let mut writer = ByteWriter::new();
    writer.write_uvarint(records.len() as u64);
    for rec in records {
        encode_record(&mut writer, rec)?;
    }
    Ok(writer.into_vec())
}

/// Decodes a binary record batch while enforcing `max_records`.
pub fn decode_record_batch(bytes: &[u8], max_records: usize) -> Result<Vec<Record>, CodecError> {
    let mut reader = ByteReader::new(bytes);
    let count = reader.read_uvarint()? as usize;
    if count > max_records {
        return Err(CodecError::RecordLimitExceeded {
            count,
            max: max_records,
        });
    }
    let mut records = Vec::with_capacity(count.min(256));
    for _ in 0..count {
        records.push(decode_record(&mut reader)?);
    }
    if reader.remaining() != 0 {
        return Err(CodecError::TrailingBytes(reader.remaining()));
    }
    Ok(records)
}

/// Stateful encoder that emits sequenced `TF01` telemetry frames.
pub struct FrameEncoder {
    config: CodecConfig,
    next_seq: u32,
    frames_encoded: u64,
    bytes_encoded: u64,
}

impl FrameEncoder {
    pub fn new() -> Self {
        Self::with_config(CodecConfig::default())
    }

    pub fn with_config(config: CodecConfig) -> Self {
        Self {
            config,
            next_seq: 1,
            frames_encoded: 0,
            bytes_encoded: 0,
        }
    }

    pub fn config(&self) -> &CodecConfig {
        &self.config
    }

    pub fn next_sequence(&self) -> u32 {
        self.next_seq
    }

    pub fn frames_encoded(&self) -> u64 {
        self.frames_encoded
    }

    pub fn bytes_encoded(&self) -> u64 {
        self.bytes_encoded
    }

    /// Encodes a single record as a 1-record frame.
    pub fn encode_single(&mut self, record: &Record) -> Result<Vec<u8>, CodecError> {
        self.encode_frame(std::slice::from_ref(record))
    }

    /// Encodes a batch of telemetry records into a framed `TF01` byte buffer.
    pub fn encode_frame(&mut self, records: &[Record]) -> Result<Vec<u8>, CodecError> {
        if records.len() > self.config.max_records_per_frame {
            return Err(CodecError::RecordLimitExceeded {
                count: records.len(),
                max: self.config.max_records_per_frame,
            });
        }
        let raw_payload = encode_record_batch(records)?;
        let (payload, compressed) = if raw_payload.len() >= self.config.compress_threshold {
            let candidate = rle_compress(&raw_payload);
            if candidate.len() < raw_payload.len() {
                (candidate, true)
            } else {
                (raw_payload, false)
            }
        } else {
            (raw_payload, false)
        };

        if payload.len() > self.config.max_frame_size {
            return Err(CodecError::FrameTooLarge {
                len: payload.len(),
                max: self.config.max_frame_size,
            });
        }

        let header = FrameHeader {
            flags: FrameFlags {
                compressed,
                checksum: self.config.include_checksum,
            },
            sequence: self.next_seq,
            payload_len: payload.len() as u32,
        };
        self.next_seq = self.next_seq.wrapping_add(1);

        let header_bytes = header.encode();
        let mut frame = Vec::with_capacity(HEADER_LEN + payload.len() + header.trailer_len());
        frame.extend_from_slice(&header_bytes);
        frame.extend_from_slice(&payload);

        if header.flags.checksum {
            let crc = crc32_ieee(&frame);
            frame.extend_from_slice(&crc.to_be_bytes());
        }

        self.frames_encoded += 1;
        self.bytes_encoded += frame.len() as u64;
        Ok(frame)
    }
}

impl Default for FrameEncoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Incremental byte-stream decoder for `TF01` frames arriving over chunked transports.
pub struct StreamingFrameDecoder {
    config: CodecConfig,
    buffer: Vec<u8>,
    stats: DecoderStats,
}

impl StreamingFrameDecoder {
    pub fn new() -> Self {
        Self::with_config(CodecConfig::default())
    }

    pub fn with_config(config: CodecConfig) -> Self {
        Self {
            config,
            buffer: Vec::with_capacity(1024),
            stats: DecoderStats::default(),
        }
    }

    pub fn config(&self) -> &CodecConfig {
        &self.config
    }

    /// Appends incoming transport bytes to the internal reassembly buffer.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// Returns the number of unconsumed bytes currently buffered.
    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    /// Discards any buffered partial bytes.
    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    /// Returns cumulative decoder metrics.
    pub fn stats(&self) -> &DecoderStats {
        &self.stats
    }

    /// Attempts to decode the next complete frame from the internal buffer.
    ///
    /// Returns `Ok(None)` if more bytes are needed before a complete frame can be decoded.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, CodecError> {
        if self.buffer.len() < HEADER_LEN {
            return Ok(None);
        }

        let header = FrameHeader::decode(&self.buffer[..HEADER_LEN])?;
        let payload_len = header.payload_len as usize;
        if payload_len > self.config.max_frame_size {
            return Err(CodecError::FrameTooLarge {
                len: payload_len,
                max: self.config.max_frame_size,
            });
        }

        let payload_end = HEADER_LEN + payload_len;
        if self.buffer.len() < payload_end {
            return Ok(None);
        }

        let trailer_len = header.trailer_len();
        let total_len = payload_end + trailer_len;

        let mut checksum_verified = false;
        if header.flags.checksum {
            if self.buffer.len() < total_len {
                return Err(CodecError::UnexpectedEof);
            }
            if self.config.verify_checksum {
                let expected = u32::from_be_bytes(
                    self.buffer[payload_end..total_len].try_into().unwrap(),
                );
                let actual = crc32_ieee(&self.buffer[..payload_end]);
                if expected != actual {
                    return Err(CodecError::ChecksumMismatch { expected, actual });
                }
                checksum_verified = true;
            }
        }

        let raw_payload = if header.flags.compressed {
            rle_decompress(
                &self.buffer[HEADER_LEN..payload_end],
                self.config.max_frame_size,
            )?
        } else {
            self.buffer[HEADER_LEN..payload_end].to_vec()
        };

        let records = decode_record_batch(&raw_payload, self.config.max_records_per_frame)?;
        self.buffer.drain(..total_len);

        self.stats.frames_decoded += 1;
        if header.flags.compressed {
            self.stats.compressed_frames += 1;
        }
        self.stats.records_decoded += records.len() as u64;
        self.stats.bytes_consumed += total_len as u64;

        Ok(Some(Frame {
            sequence: header.sequence,
            compressed: header.flags.compressed,
            checksum_verified,
            records,
        }))
    }

    /// Drains all currently complete frames from the buffer.
    pub fn decode_all(&mut self) -> Result<Vec<Frame>, CodecError> {
        let mut frames = Vec::new();
        while let Some(frame) = self.next_frame()? {
            frames.push(frame);
        }
        Ok(frames)
    }
}

impl Default for StreamingFrameDecoder {
    fn default() -> Self {
        Self::new()
    }
}
"""

TESTS_INTEGRATION_RS = r"""use telemetric::codec::{
    crc32_ieee, decode_svarint, encode_svarint, rle_compress, rle_decompress, CodecConfig,
    CodecError, FrameEncoder, StreamingFrameDecoder,
};
use telemetric::query::{format_expr, match_glob, CompiledQuery, Record, Value};
use telemetric::FilterPipeline;

fn sample_record() -> Record {
    Record::new(1_700_000_000_000, 4, "checkout-api", "prod-us-east-1a")
        .with_tag("env", Value::Str("prod".to_string()))
        .with_tag("region", Value::Str("us-east-1".to_string()))
        .with_tag("retries", Value::Int(3))
        .with_tag("msg", Value::Str("err: retry err: timeout".to_string()))
        .with_metric("latency_ms", 185.5)
        .with_metric("total", 100.0)
        .with_metric("tax", 30.0)
        .with_metric("discount", 20.0)
}

#[test]
fn query_boolean_and_comparison_filters() {
    let rec = sample_record();
    let q = CompiledQuery::compile(
        "service == 'checkout-api' AND severity >= 3 AND metrics.latency_ms > 100.0",
    )
    .expect("compile");
    assert!(q.matches(&rec).expect("matches"));
    assert!(q.fields().contains("service"));
    assert!(q.fields().contains("metrics.latency_ms"));
}

#[test]
fn query_in_list_between_and_exists() {
    let rec = sample_record();
    let q = CompiledQuery::compile(
        "tags.env IN ['prod', 'staging'] AND severity BETWEEN 2 AND 5 AND EXISTS(tags.region) AND NOT EXISTS(tags.missing)",
    )
    .expect("compile");
    assert!(q.matches(&rec).expect("matches"));
}

#[test]
fn query_builtin_functions_and_constant_folding() {
    let rec = sample_record();
    let q = CompiledQuery::compile_optimized(
        "upper(tags.env) == 'PROD' AND len(service) == 12 AND coalesce(tags.absent, 'fallback') == 'fallback'",
    )
    .expect("compile");
    assert!(q.matches(&rec).expect("matches"));
    assert!(!format_expr(q.expr()).is_empty());
}

#[test]
fn query_simple_glob_patterns() {
    assert!(match_glob("checkout-*", "checkout-api"));
    assert!(match_glob("prod-??-east-1?", "prod-us-east-1a"));
    assert!(!match_glob("billing-*", "checkout-api"));
}

#[test]
fn query_chained_subtraction_and_division_left_associative() {
    let rec = sample_record();
    let sub_q = CompiledQuery::compile("100 - 30 - 20").expect("compile");
    assert_eq!(sub_q.evaluate(&rec).expect("eval"), Value::Int(50));

    let mixed_q = CompiledQuery::compile("100 - 40 + 10").expect("compile");
    assert_eq!(mixed_q.evaluate(&rec).expect("eval"), Value::Int(70));

    let div_q = CompiledQuery::compile("100 / 10 / 2").expect("compile");
    assert_eq!(div_q.evaluate(&rec).expect("eval"), Value::Int(5));

    let field_q =
        CompiledQuery::compile("metrics.total - metrics.tax - metrics.discount == 50.0")
            .expect("compile");
    assert!(field_q.matches(&rec).expect("matches"));
}

#[test]
fn query_glob_backtracking_with_repeated_substrings() {
    assert!(match_glob("*.svc.prod", "orders.svc.staging.svc.prod"));
    assert!(match_glob("*err*timeout", "err: retry err: timeout"));
    assert!(match_glob("a*c", "abcbc"));

    let rec = sample_record();
    let q = CompiledQuery::compile("tags.msg ~= '*err*timeout'").expect("compile");
    assert!(q.matches(&rec).expect("matches"));
}

#[test]
fn codec_crc32_standard_check_vector() {
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
}

#[test]
fn codec_signed_varint_roundtrip() {
    for val in [0i64, 1, -1, 2, -2, 127, -128, 1_000_000, -1_000_000, i64::MAX, i64::MIN] {
        let mut buf = Vec::new();
        encode_svarint(val, &mut buf);
        let (decoded, read) = decode_svarint(&buf).expect("decode_svarint");
        assert_eq!(decoded, val);
        assert_eq!(read, buf.len());
    }
}

#[test]
fn codec_rle_roundtrip_with_escape_bytes() {
    let mut data = Vec::new();
    data.extend_from_slice(&[0xAA; 40]);
    data.extend_from_slice(&[0xFF, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0x02]);
    data.extend_from_slice(b"telemetry-payload-sample");
    let compressed = rle_compress(&data);
    assert!(compressed.len() < data.len());
    let restored = rle_decompress(&compressed, 4096).expect("decompress");
    assert_eq!(restored, data);
}

#[test]
fn codec_single_chunk_frame_roundtrip_and_checksum_corruption() {
    let mut enc = FrameEncoder::new();
    let rec = sample_record();
    let mut wire = enc.encode_single(&rec).expect("encode");

    let mut dec = StreamingFrameDecoder::new();
    dec.feed(&wire);
    let frame = dec.next_frame().expect("decode").expect("frame");
    assert_eq!(frame.sequence, 1);
    assert!(frame.checksum_verified);
    assert_eq!(frame.records, vec![rec]);

    // Flip a payload byte and verify checksum rejection
    let idx = wire.len() - 6;
    wire[idx] ^= 0x01;
    let mut dec_bad = StreamingFrameDecoder::new();
    dec_bad.feed(&wire);
    assert!(matches!(
        dec_bad.next_frame(),
        Err(CodecError::ChecksumMismatch { .. })
    ));
}

#[test]
fn codec_streaming_decoder_handles_split_checksum_trailer() {
    let mut enc = FrameEncoder::with_config(CodecConfig::default().with_checksum(true));
    let rec = sample_record();
    let wire = enc.encode_single(&rec).expect("encode");

    // Split right before the last 2 bytes of the 4-byte CRC-32 trailer
    let split = wire.len() - 2;
    let mut dec = StreamingFrameDecoder::new();
    dec.feed(&wire[..split]);
    assert_eq!(
        dec.next_frame().expect("partial checksum trailer should return Ok(None)"),
        None
    );

    dec.feed(&wire[split..]);
    let frame = dec
        .next_frame()
        .expect("complete frame")
        .expect("expected decoded frame");
    assert_eq!(frame.records, vec![rec]);
    assert_eq!(dec.buffered_len(), 0);
}

#[test]
fn pipeline_filters_whole_frames_end_to_end() {
    let mut enc = FrameEncoder::new();
    let r1 = sample_record();
    let r2 = Record::new(1_700_000_000_100, 1, "auth-api", "prod-eu-1a")
        .with_tag("env", Value::Str("prod".to_string()));
    let wire = enc.encode_frame(&[r1.clone(), r2]).expect("encode");

    let mut pipe =
        FilterPipeline::new("severity >= 4 AND tags.env == 'prod'", CodecConfig::default())
            .expect("pipeline");
    let matched = pipe.ingest_chunk(&wire).expect("ingest");
    assert_eq!(matched, vec![r1]);
    assert_eq!(pipe.stats().records_inspected, 2);
    assert_eq!(pipe.stats().records_matched, 1);
}
"""

FILES: dict[str, str] = {
    ".gitignore": GITIGNORE,
    "Cargo.toml": CARGO_TOML,
    "src/lib.rs": SRC_LIB_RS,
    "src/record.rs": SRC_RECORD_RS,
    "src/query.rs": SRC_QUERY_RS,
    "src/codec.rs": SRC_CODEC_RS,
    "tests/integration_test.rs": TESTS_INTEGRATION_RS,
}


def setup(workspace: Path) -> None:
    workspace.mkdir(parents=True, exist_ok=True)
    for rel_path, content in FILES.items():
        target = workspace / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=workspace, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=workspace, check=True)
    subprocess.run(["git", "add", "."], cwd=workspace, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial snapshot"], cwd=workspace, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())
