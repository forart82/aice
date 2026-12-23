use std::str::FromStr;

pub use crate::logs_types::EphemeralExcludedCounts;
pub use crate::problems_filter_ext::{BulkSolvePreview, BulkSolveResult, ProblemQueryExtra, StatsFilter};
pub use crate::problems_scope::{BulkSolveScope, ProblemQueryOptions, StatsFilterExt};
pub use crate::system_health::{
    ConversationDbStatus, HistoryCoverage, SystemHealthWarningItem, SystemHealthWarnings,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProblemStatus {
    Open,
    Solved,
}

impl ProblemStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Solved => "solved",
        }
    }
}

impl FromStr for ProblemStatus {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "open" => Ok(Self::Open),
            "solved" | "resolved" | "closed" => Ok(Self::Solved),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProblemKind {
    Error,
    SilentPattern,
    Manual,
}

impl ProblemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::SilentPattern => "silent_pattern",
            Self::Manual => "manual",
        }
    }
}

impl FromStr for ProblemKind {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" | "errors" => Ok(Self::Error),
            "silent_pattern" | "silent" | "pattern" => Ok(Self::SilentPattern),
            "manual" => Ok(Self::Manual),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProblemSort {
    #[default]
    OpenFirst,
    Recurrence,
    Wasted,
    Recent,
}

impl ProblemSort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenFirst => "open_first",
            Self::Recurrence => "recurrence",
            Self::Wasted => "wasted",
            Self::Recent => "recent",
        }
    }
}

impl FromStr for ProblemSort {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "open_first" | "open" | "default" => Ok(Self::OpenFirst),
            "recurrence" | "repeating" | "count" => Ok(Self::Recurrence),
            "wasted" | "tokens" => Ok(Self::Wasted),
            "recent" | "latest" => Ok(Self::Recent),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemFilter {
    pub project: Option<String>,
    pub status: Option<ProblemStatus>,
    pub kind: Option<ProblemKind>,
    pub regressed: Option<bool>,
    pub repeating: Option<bool>,
    pub surface: Option<String>,
    pub operation: Option<String>,
    pub agent: Option<String>,
    pub window_ms: Option<u64>,
    pub query: Option<String>,
    pub hide_ephemeral: bool,
    pub sort: ProblemSort,
}

impl Default for ProblemFilter {
    fn default() -> Self {
        Self {
            project: None,
            status: None,
            kind: None,
            regressed: None,
            repeating: None,
            surface: None,
            operation: None,
            agent: None,
            window_ms: None,
            query: None,
            hide_ephemeral: true,
            sort: ProblemSort::OpenFirst,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnReplayStep {
    pub turn: usize,
    pub role: String,
    pub tool: String,
    pub summary: String,
    pub bytes: usize,
    pub input_tokens: usize,
    pub cache_read_tokens: usize,
    pub output_tokens: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemOccurrence {
    pub timestamp_ms: u64,
    pub project_root: String,
    pub project_name: String,
    pub file_path: String,
    pub operation: String,
    pub surface: String,
    pub agent: String,
    pub aice_version: Option<String>,
    pub wasted_tokens: usize,
    pub extra_turns: usize,
    pub message: String,
    pub turn_replay: Vec<TurnReplayStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemSummary {
    pub id: String,
    pub fingerprint: String,
    pub title: String,
    pub category: String,
    pub kind: ProblemKind,
    pub status: ProblemStatus,
    pub regressed: bool,
    pub regression_count: usize,
    pub occurrences: usize,
    pub extra_turns_est: usize,
    pub wasted_tokens: usize,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub projects: Vec<String>,
    pub project_names: Vec<String>,
    pub surfaces: Vec<String>,
    pub operations: Vec<String>,
    pub agents: Vec<String>,
    pub versions_seen: Vec<String>,
    pub solved_at_ms: Option<u64>,
    pub fixed_in_version: Option<String>,
    pub fixed_commit: Option<String>,
    pub resolution_note: Option<String>,
    pub trend_7d: [usize; 7],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AffectedFileCount {
    pub file: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemDetail {
    pub summary: ProblemSummary,
    pub recent_occurrences: Vec<ProblemOccurrence>,
    pub total_occurrences: usize,
    pub offset: usize,
    pub limit: usize,
    pub has_more: bool,
    pub affected_files: Vec<AffectedFileCount>,
    pub total_affected_files: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProblemCounts {
    pub open: usize, pub regressed: usize, pub solved: usize, pub repeating: usize,
    pub errors: usize, pub silent_patterns: usize, pub manual: usize,
    pub occurrences_7d: usize, pub total_occurrences: usize,
    pub error_occurrences: usize, pub silent_occurrences: usize,
    pub manual_occurrences: usize, pub benign_errors: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProblemsFacets {
    pub surfaces: Vec<String>, pub operations: Vec<String>,
    pub agents: Vec<String>, pub versions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectOverview {
    pub project_root: String, pub project_name: String,
    pub open_problems: usize, pub regressed_problems: usize,
    pub solved_problems: usize, pub repeating_problems: usize,
    pub total_occurrences: usize, pub total_calls: usize,
    pub net_saved_tokens: isize, pub fallback_ops: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProblemsListResponse {
    pub counts: ProblemCounts,
    pub projects: Vec<ProjectOverview>,
    pub facets: ProblemsFacets,
    pub problems: Vec<ProblemSummary>,
    pub history_coverage: HistoryCoverage,
    pub system_health: SystemHealthWarnings,
    pub ephemeral_excluded: EphemeralExcludedCounts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryCount {
    pub category: String,
    pub kind: ProblemKind,
    pub problems: usize,
    pub occurrences: usize,
    pub wasted_tokens: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionAnomaly {
    pub session_id: String,
    pub project_root: String,
    pub turns: usize,
    pub files_touched: usize,
    pub read_calls: usize,
    pub turns_per_file: f64,
    pub reads_per_file: f64,
    pub max_consecutive_read_streak: usize,
    pub extra_read_turns: usize,
    pub timestamp_ms: u64,
    pub aice_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectDetailReport {
    pub overview: ProjectOverview,
    pub problems: Vec<ProblemSummary>,
    pub top_causes: Vec<CategoryCount>,
    pub routing: crate::routing::RoutingStats,
    pub gain: Option<crate::gain_types::ProjectGainSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManualProblemInput {
    pub title: String,
    pub project_root: String,
    pub category: Option<String>,
    pub description: Option<String>,
    pub file_path: Option<String>,
    pub operation: Option<String>,
    pub surface: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProblemStatePatch {
    pub status: Option<ProblemStatus>,
    pub resolution_note: Option<String>,
    pub fixed_in_version: Option<String>,
    pub fixed_commit: Option<String>,
}
