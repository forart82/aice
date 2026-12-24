pub mod analyze;
pub mod analyze_format;
pub mod analyze_transcript;
mod analyze_transcript_codex;
mod analyze_transcript_db;
mod analyze_transcript_extract;
mod analyze_transcript_formats;
mod analyze_transcript_scan;
mod analyze_transcript_shell;
mod analyze_transcript_shell_lex;
mod bpe;
pub mod economics;
mod economics_dist;
pub mod economics_reconcile;
mod economics_rollup;
mod economics_turns;
pub mod env;
mod error_classify;
pub mod error_log;
pub mod error_norm;
mod gain_buckets;
pub mod gain_format;
pub mod gain_json;
pub mod gain_report;
mod gain_types;
pub mod ledger;
mod ledger_read;
mod logs_filter;
mod logs_index;
pub mod logs_json;
mod logs_materialize;
pub mod logs_query;
pub mod logs_types;
pub mod meter;
mod patterns;
mod patterns_extra;
mod patterns_transcript;
mod patterns_transcript_args;
mod patterns_transcript_codex;
mod patterns_transcript_extract;
mod patterns_transcript_hydrate;
mod patterns_transcript_reads;
mod patterns_transcript_reconcile;
mod patterns_transcript_res;
mod patterns_transcript_rules;
mod patterns_transcript_util;
mod patterns_transcript_v2;
pub mod problem_brief;
pub mod problems;
mod problems_cache;
mod problems_dedup;
mod problems_filter_ext;
pub mod problems_json;
mod problems_projects;
mod problems_query;
mod problems_scope;
mod problems_shared;
mod problems_stats_json;
mod problems_transcripts;
pub mod problems_types;
mod project_filter;
mod project_rollup;
pub mod record;
mod record_codec;
pub mod routing;
mod sqlite_btree;
mod sqlite_wal;
mod system_health;
pub mod time_hash;
mod transcript_index;
mod transcript_index_codec;
mod triage_codec;
mod triage_store;
mod version_timeline;
mod worktree_resolve;

pub use analyze::{AnalyzeOptions, ProjectAnalyzeReport, analyze_project, analyze_report_to_json};
pub use analyze_format::format_analyze_report;
pub use analyze_transcript_db::load_agy_db_workspaces_with_status;
pub use analyze_transcript_scan::TranscriptSource;
pub use bpe::{BpeCounts, count_both, count_cl100k, count_lines, count_o200k};
pub use economics::{HonestDistributionStats, compute_honest_distribution};
pub use economics_reconcile::{
    QUOTA_W_CACHE_READ, QUOTA_W_OUTPUT, QUOTA_W_UNCACHED_IN, compute_billable_quota,
};
pub use env::{resolve_effective_project_root, resolve_worktree_parent_repo};
pub use error_log::{
    LEGACY_ERROR_MESSAGE_CAP, MAX_ERROR_MESSAGE_CHARS, RecordTelemetryErrorInput,
    TelemetryErrorEvent, classify_friction_cause, is_benign_non_error_message,
    is_legacy_truncated_error_message, load_telemetry_errors, record_error_event,
};
pub use gain_format::{
    format_global_gain_dashboard, format_global_gain_dashboard_with_options,
    format_honest_command_table, format_project_gain_detail,
    format_project_gain_detail_with_options,
};
pub use gain_json::{
    compact_result_to_json, gain_report_to_json, project_detail_to_json, reset_result_to_json,
};
pub use gain_report::{
    FullGainReport, GainQuery, GainReport, build_gain_report, build_gain_report_from_slices,
    summarize_ledger,
};
pub use ledger::{
    CompactionResult, ResetResult, append_routing_event, check_routing_ledger_health,
    compact_telemetry_ledger, load_routing_events, load_telemetry_events,
    record_hook_routing_event, reset_telemetry_history, with_suppressed_telemetry,
};
pub use ledger_read::load_routing_events_with_versions;
pub use logs_json::complete_logs_to_json;
pub use logs_query::{export_complete_logs, query_complete_logs};
pub use logs_types::{
    CompleteLogFacets, CompleteLogFilter, CompleteLogItem, CompleteLogMetrics, CompleteLogResponse,
    DEFAULT_COMPLETE_LOG_LIMIT, EphemeralExcludedCounts, LogExportFormat, LogIndexEntry, LogSort,
    LogStream, MAX_COMPLETE_LOG_LIMIT, ProblemDetailSearchOptions, StreamCounts,
};
pub use meter::{
    TelemetryMeterInput, TelemetryOpKind, TelemetryRichInput, TelemetryRichSummary,
    TelemetrySummary, meter_payload, meter_rich_payload, meter_rich_payload_with_write_wire,
    meter_rich_payload_with_write_wire_and_flags, record_cli_failure_telemetry,
};
pub use problem_brief::render_problem_brief_md;
pub use problems::{
    CentralTelemetryCache, CentralTelemetrySnapshot, SharedTelemetryCache, available_versions,
    bulk_solve_problems_before_version, bulk_solve_problems_before_version_scoped,
    create_manual_problem, get_problem_detail, get_problem_detail_filtered,
    get_problem_detail_paged, get_problem_detail_with_options, get_problem_detail_with_search,
    get_project_detail, get_project_detail_filtered, list_projects, list_projects_filtered,
    load_central_problems_snapshot, patch_problem_state, preview_bulk_solve_scoped,
    query_problems, query_problems_filtered, query_problems_with_options,
};
pub use problems_shared::run_background_transcript_backfill;
pub use problems_json::{
    build_central_stats_json, build_central_stats_json_filtered,
    build_central_stats_json_filtered_ext, build_gain_report_filtered,
    build_gain_report_filtered_ext, central_project_detail_to_json, problem_detail_to_json,
    problem_summary_to_json, problems_list_to_json, projects_list_to_json,
};
pub use problems_transcripts::{
    BACKFILL_CHUNK_SIZE, SYNC_STARTUP_MISS_BUDGET, backfill_transcripts_from_sources,
    select_live_transcripts_from_sources,
};
pub use problems_types::{
    AffectedFileCount, BulkSolvePreview, BulkSolveResult, BulkSolveScope, CategoryCount,
    ConversationDbStatus, HistoryCoverage, ManualProblemInput, ProblemCounts, ProblemDetail,
    ProblemFilter, ProblemKind, ProblemOccurrence, ProblemQueryExtra, ProblemQueryOptions,
    ProblemSort, ProblemStatePatch, ProblemStatus, ProblemSummary, ProblemsFacets,
    ProblemsListResponse, ProjectDetailReport, ProjectOverview, SessionAnomaly, StatsFilter,
    StatsFilterExt, SystemHealthWarningItem, SystemHealthWarnings, TurnReplayStep,
};
pub use record::{CanonicalTelemetryCommand, TelemetryEvent, detect_language_name};
pub use routing::{
    RoutingEvent, RoutingHealthSummary, RoutingStats, compute_routing_stats,
    is_expected_bypass_reason, parse_routing_line_with_version,
};
pub use system_health::evaluate_system_health;
