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
pub mod economics_reconcile;
mod economics_turns;
pub mod env;
pub mod error_log;
mod gain_buckets;
pub mod gain_format;
pub mod gain_json;
pub mod gain_report;
mod gain_types;
pub mod ledger;
mod ledger_read;
pub mod meter;
mod project_filter;
pub mod record;
mod record_codec;
pub mod routing;
pub mod time_hash;

pub use analyze::{AnalyzeOptions, ProjectAnalyzeReport, analyze_project, analyze_report_to_json};
pub use analyze_format::format_analyze_report;
pub use bpe::{BpeCounts, count_both, count_cl100k, count_lines, count_o200k};
pub use economics_reconcile::{
    QUOTA_W_CACHE_READ, QUOTA_W_OUTPUT, QUOTA_W_UNCACHED_IN, compute_billable_quota,
};
pub use error_log::{
    RecordTelemetryErrorInput, TelemetryErrorEvent, classify_friction_cause,
    is_benign_non_error_message, load_telemetry_errors, record_error_event,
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
    FullGainReport, GainQuery, GainReport, build_gain_report, summarize_ledger,
};
pub use ledger::{
    CompactionResult, ResetResult, append_routing_event, check_routing_ledger_health,
    compact_telemetry_ledger, load_routing_events, load_telemetry_events,
    record_hook_routing_event, reset_telemetry_history, with_suppressed_telemetry,
};
pub use meter::{
    TelemetryMeterInput, TelemetryOpKind, TelemetryRichInput, TelemetryRichSummary,
    TelemetrySummary, meter_payload, meter_rich_payload, meter_rich_payload_with_write_wire,
    record_cli_failure_telemetry,
};
pub use record::{CanonicalTelemetryCommand, TelemetryEvent, detect_language_name};
pub use routing::{RoutingEvent, RoutingHealthSummary, RoutingStats, compute_routing_stats};
