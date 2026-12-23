use std::str::FromStr;

use crate::problems_types::{HistoryCoverage, TurnReplayStep};

pub const DEFAULT_COMPLETE_LOG_LIMIT: usize = 100;
pub const MAX_COMPLETE_LOG_LIMIT: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogStream {
    #[default]
    All,
    Errors,
    Silent,
    Problems,
    Gains,
    Routing,
    Manual,
}

impl LogStream {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Errors => "errors",
            Self::Silent => "silent",
            Self::Problems => "problems",
            Self::Gains => "gains",
            Self::Routing => "routing",
            Self::Manual => "manual",
        }
    }
}

impl FromStr for LogStream {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "all" => Ok(Self::All),
            "errors" | "error" => Ok(Self::Errors),
            "silent" | "silent_patterns" | "silent_pattern" => Ok(Self::Silent),
            "problems" | "problem" => Ok(Self::Problems),
            "gains" | "gain" | "ops" | "operations" => Ok(Self::Gains),
            "routing" | "hook" | "hooks" => Ok(Self::Routing),
            "manual" => Ok(Self::Manual),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogSort {
    #[default]
    Newest,
    Oldest,
}

impl LogSort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Newest => "newest",
            Self::Oldest => "oldest",
        }
    }
}

impl FromStr for LogSort {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "newest" | "desc" | "latest" => Ok(Self::Newest),
            "oldest" | "asc" | "earliest" => Ok(Self::Oldest),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogExportFormat {
    #[default]
    Ndjson,
    Json,
    Csv,
}

impl LogExportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ndjson => "ndjson",
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Ndjson => "application/x-ndjson; charset=utf-8",
            Self::Json => "application/json; charset=utf-8",
            Self::Csv => "text/csv; charset=utf-8",
        }
    }
}

impl FromStr for LogExportFormat {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "ndjson" | "jsonl" => Ok(Self::Ndjson),
            "json" => Ok(Self::Json),
            "csv" => Ok(Self::Csv),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogRef {
    Error(u32),
    Silent(u32, u32),
    Gain(u32),
    Routing(u32),
    Manual(u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogIndexEntry {
    pub timestamp_ms: u64,
    pub(crate) log_ref: LogRef,
    pub is_ephemeral: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamCounts {
    pub all: usize,
    pub errors: usize,
    pub benign_errors: usize,
    pub silent: usize,
    pub problems: usize,
    pub gains: usize,
    pub routing: usize,
    pub manual: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EphemeralExcludedCounts {
    pub total: usize,
    pub errors: usize,
    pub silent: usize,
    pub gains: usize,
    pub routing: usize,
    pub manual: usize,
    pub projects: usize,
    pub transcripts: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompleteLogFilter {
    pub stream: LogStream,
    pub project: Option<String>,
    pub version: Option<String>,
    pub window_ms: Option<u64>,
    pub since_ms: Option<u64>,
    pub surface: Option<String>,
    pub operation: Option<String>,
    pub category: Option<String>,
    pub fingerprint: Option<String>,
    pub problem_id: Option<String>,
    pub status: Option<String>,
    pub query: Option<String>,
    pub hide_ephemeral: bool,
    pub sort: LogSort,
    pub offset: usize,
    pub limit: usize,
}

impl Default for CompleteLogFilter {
    fn default() -> Self {
        Self {
            stream: LogStream::All,
            project: None,
            version: None,
            window_ms: None,
            since_ms: None,
            surface: None,
            operation: None,
            category: None,
            fingerprint: None,
            problem_id: None,
            status: None,
            query: None,
            hide_ephemeral: true,
            sort: LogSort::Newest,
            offset: 0,
            limit: DEFAULT_COMPLETE_LOG_LIMIT,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompleteLogMetrics {
    pub wasted_tokens: Option<usize>,
    pub extra_turns: Option<usize>,
    pub native_chars: Option<usize>,
    pub aice_chars: Option<usize>,
    pub native_cl100k: Option<usize>,
    pub aice_cl100k: Option<usize>,
    pub realistic_native_cl100k: Option<usize>,
    pub realistic_saved_cl100k: Option<isize>,
    pub hook_routed: Option<bool>,
    pub voluntary: Option<bool>,
    pub is_expected_bypass: Option<bool>,
    pub routing_action: Option<String>,
    pub routing_reason: Option<String>,
    pub tool: Option<String>,
    pub language: Option<String>,
    pub is_write: Option<bool>,
    pub is_search_mode: Option<bool>,
    pub is_truncated: Option<bool>,
    pub read_flags: Vec<String>,
    pub multi_files: Vec<String>,
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompleteLogItem {
    pub log_id: String,
    pub stream: &'static str,
    pub timestamp_ms: u64,
    pub project_root: String,
    pub project_name: String,
    pub raw_project_root: String,
    pub is_ephemeral: bool,
    pub surface: String,
    pub agent: String,
    pub operation: String,
    pub file_path: String,
    pub aice_version: Option<String>,
    pub outcome: String,
    pub benign: bool,
    pub problem_id: Option<String>,
    pub problem_status: Option<String>,
    pub fingerprint: Option<String>,
    pub category: String,
    pub title: String,
    pub message: String,
    pub legacy_truncated: bool,
    pub metrics: CompleteLogMetrics,
    pub turn_replay: Vec<TurnReplayStep>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompleteLogFacets {
    pub surfaces: Vec<String>,
    pub operations: Vec<String>,
    pub categories: Vec<String>,
    pub agents: Vec<String>,
    pub versions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompleteLogResponse {
    pub offset: usize,
    pub limit: usize,
    pub total_matched: usize,
    pub has_more: bool,
    pub sort: LogSort,
    pub stream: LogStream,
    pub hide_ephemeral: bool,
    pub stream_counts: StreamCounts,
    pub ephemeral_excluded: EphemeralExcludedCounts,
    pub facets: CompleteLogFacets,
    pub history_coverage: HistoryCoverage,
    pub items: Vec<CompleteLogItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProblemDetailSearchOptions {
    pub query: Option<String>,
    pub sort_oldest: bool,
}
